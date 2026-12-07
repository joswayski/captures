import Foundation
import CoreGraphics
import ImageIO
import CCapturesSettings

/// UI-thread-only owner of shared crop aspect-latching and clamping geometry.
/// No worker session or JSON is borrowed during pointer feedback.
final class NativeEditorCropDrag {
    private let handle: OpaquePointer

    init?(origin: CGPoint, canvas: CGSize, aspect: Double, shift: Bool) {
        guard let handle = captures_editor_crop_begin_v1(
            CapturesSelectionPoint(x: origin.x, y: origin.y),
            CapturesSelectionBounds(width: canvas.width, height: canvas.height), aspect, shift)
        else { return nil }
        self.handle = handle
    }

    deinit { captures_editor_crop_free_v1(handle) }

    func update(current: CGPoint, aspect: Double, shift: Bool) -> CGRect? {
        var output = CapturesSelectionRect()
        guard captures_editor_crop_update_v1(handle,
            CapturesSelectionPoint(x: current.x, y: current.y), aspect, shift, &output)
        else { return nil }
        return CGRect(x: output.x, y: output.y, width: output.width, height: output.height)
    }
}

/// UI-thread-only, ephemeral viewport geometry. This never crosses the editor
/// session/JSON boundary and therefore cannot dirty a document or draft.
struct NativeEditorViewport: Equatable {
    var zoomPercent = 0.0
    var panX = 0.0
    var panY = 0.0

    private var native: CapturesEditorViewport {
        CapturesEditorViewport(zoom_percent: zoomPercent, pan_x: panX, pan_y: panY)
    }

    func rect(fit: CGRect, canvas: CGSize) -> CGRect? {
        var output = CapturesSelectionRect()
        guard captures_editor_viewport_rect_v1(native,
            CapturesSelectionRect(x: fit.minX, y: fit.minY, width: fit.width, height: fit.height),
            CapturesSelectionBounds(width: canvas.width, height: canvas.height), &output) else { return nil }
        return CGRect(x: output.x, y: output.y, width: output.width, height: output.height)
    }

    func zoomed(to percent: Double, anchor: CGPoint, fit: CGRect, canvas: CGSize) -> Self? {
        var output = CapturesEditorViewport()
        guard captures_editor_viewport_zoom_v1(native,
            CapturesSelectionRect(x: fit.minX, y: fit.minY, width: fit.width, height: fit.height),
            CapturesSelectionBounds(width: canvas.width, height: canvas.height), percent,
            CapturesSelectionPoint(x: anchor.x, y: anchor.y), &output) else { return nil }
        return Self(zoomPercent: output.zoom_percent, panX: output.pan_x, panY: output.pan_y)
    }

    static func wheelFactor(deltaPixels: Double) -> Double? {
        let value = captures_editor_viewport_wheel_factor_v1(deltaPixels)
        return value.isFinite && value > 0 ? value : nil
    }

    static func sliderPosition(percent: Double) -> Double? {
        let value = captures_editor_viewport_slider_position_v1(percent)
        return value.isFinite ? value : nil
    }

    static func sliderZoom(position: Double) -> Double? {
        let value = captures_editor_viewport_slider_zoom_v1(position)
        return value.isFinite ? value : nil
    }
}

/// Copies shared preview geometry out of its short-lived C owner. No session
/// worker or JSON is involved in drawing pointer feedback.
struct NativeEditorDrawGeometry {
    let points: [CGPoint]
    let strokeWidth: Double

    init?(arrow: Bool, samples: [CGPoint]) {
        self.init(kind: arrow ? 0 : 1, samples: samples)
    }

    init?(kind: UInt32, samples: [CGPoint], strokeWidth: Double? = nil) {
        let input = samples.map { CapturesSelectionPoint(x: $0.x, y: $0.y) }
        var output = CapturesEditorDrawPoints()
        let handle = input.withUnsafeBufferPointer {
            if let strokeWidth {
                return captures_editor_draw_geometry_v2(kind, $0.baseAddress, $0.count, strokeWidth, &output)
            }
            return captures_editor_draw_geometry_v1(kind, $0.baseAddress, $0.count, &output)
        }
        guard let handle else { return nil }
        defer { captures_editor_draw_geometry_free_v1(handle) }
        points = UnsafeBufferPointer(start: output.data, count: output.length)
            .map { CGPoint(x: $0.x, y: $0.y) }
        self.strokeWidth = output.stroke_width
    }
}

struct NativeEditorRotationHandle {
    let anchor: CGPoint
    let handle: CGPoint
    let hitRadius: Double

    init?(outline: [CGPoint], radians: Double, displayScale: Double, canvas: CGSize) {
        guard outline.count == 4 else { return nil }
        let input = outline.map { CapturesSelectionPoint(x: $0.x, y: $0.y) }
        var output = CapturesEditorRotationHandle()
        let succeeded = input.withUnsafeBufferPointer {
            captures_editor_rotation_handle_v1($0.baseAddress, radians, displayScale,
                CapturesSelectionBounds(width: canvas.width, height: canvas.height), &output)
        }
        guard succeeded else { return nil }
        anchor = CGPoint(x: output.anchor.x, y: output.anchor.y)
        handle = CGPoint(x: output.handle.x, y: output.handle.y)
        hitRadius = output.hit_radius
    }
}

struct NativeEditorRotationPreview {
    let radians: Double
    let outline: [CGPoint]

    init?(outline: [CGPoint], radians: Double, start: CGPoint, current: CGPoint, snap: Bool,
          snapDegrees: Double = 15) {
        guard outline.count == 4 else { return nil }
        let input = outline.map { CapturesSelectionPoint(x: $0.x, y: $0.y) }
        var output = CapturesEditorRotationPreview()
        let succeeded = input.withUnsafeBufferPointer {
            captures_editor_rotation_preview_v2($0.baseAddress, radians,
                CapturesSelectionPoint(x: start.x, y: start.y),
                CapturesSelectionPoint(x: current.x, y: current.y), snap, snapDegrees, &output)
        }
        guard succeeded else { return nil }
        self.radians = output.radians
        self.outline = withUnsafePointer(to: &output.outline) {
            $0.withMemoryRebound(to: CapturesSelectionPoint.self, capacity: 4) {
                Array(UnsafeBufferPointer(start: $0, count: 4)).map { CGPoint(x: $0.x, y: $0.y) }
            }
        }
    }
}

struct NativeEditorAlignmentGuide: Equatable {
    enum Orientation: UInt32 { case vertical = 0, horizontal = 1 }
    let orientation: Orientation
    let position: Double
}

struct NativeEditorResizePreview {
    let outline: [CGPoint]
    let guides: [NativeEditorAlignmentGuide]

    init?(_ output: CapturesEditorResizePreview) {
        var output = output
        guard output.guide_count <= 4 else { return nil }
        outline = withUnsafePointer(to: &output.outline) {
            $0.withMemoryRebound(to: CapturesSelectionPoint.self, capacity: 4) {
                Array(UnsafeBufferPointer(start: $0, count: 4)).map { CGPoint(x: $0.x, y: $0.y) }
            }
        }
        let guideCount = output.guide_count
        guides = withUnsafePointer(to: &output.guides) {
            $0.withMemoryRebound(to: CapturesEditorAlignmentGuide.self, capacity: 4) {
                Array(UnsafeBufferPointer(start: $0, count: guideCount)).compactMap { guide -> NativeEditorAlignmentGuide? in
                    guard let orientation = NativeEditorAlignmentGuide.Orientation(rawValue: guide.orientation) else { return nil }
                    return NativeEditorAlignmentGuide(orientation: orientation, position: guide.position)
                }
            }
        }
        guard guides.count == guideCount else { return nil }
    }
}

/// Owns the immutable Rust drag for the complete gesture, including modifier changes.
/// Creating this owner before decoding the response guarantees malformed responses
/// cannot leak a successfully-created native drag.
final class NativeEditorResizeDrag {
    private let handle: OpaquePointer

    private init(handle: OpaquePointer) { self.handle = handle }
    deinit { captures_editor_resize_free_v1(handle) }

    static func begin(documentJSON: String, textBoundsJSON: String? = nil, layerID: String, point: CGPoint,
                      displayScale: Double) throws -> (NativeEditorResizeDrag?, Int?) {
        var nativeDrag: OpaquePointer?
        let response = documentJSON.withCString { document in
            layerID.withCString { layer in
                (textBoundsJSON ?? "").withCString { bounds in
                    captures_editor_resize_begin_v2(document, textBoundsJSON == nil ? nil : bounds, layer,
                        CapturesSelectionPoint(x: point.x, y: point.y), displayScale, &nativeDrag)
                }
            }
        }
        let owner = nativeDrag.map(NativeEditorResizeDrag.init)
        guard let response else { throw AppBridgeError.invalidResponse }
        defer { captures_settings_free_v1(response) }
        let result = try AppBridge.decode(Data(bytes: response, count: strlen(response)))
        if result["handle"] is NSNull {
            guard owner == nil else { throw AppBridgeError.invalidResponse }
            return (nil, nil)
        }
        guard let number = result["handle"] as? NSNumber,
              (0...7).contains(number.intValue), let owner else {
            throw AppBridgeError.invalidResponse
        }
        return (owner, number.intValue)
    }

    func preview(current: CGPoint, lockAspect: Bool) -> NativeEditorResizePreview? {
        var output = CapturesEditorResizePreview()
        guard captures_editor_resize_preview_v1(handle,
            CapturesSelectionPoint(x: current.x, y: current.y), lockAspect, &output) else { return nil }
        return NativeEditorResizePreview(output)
    }
}

/// Owns the immutable original move geometry and snap lines for one pointer gesture.
final class NativeEditorMoveDrag {
    private let handle: OpaquePointer
    private var textBoundsJSON: String?

    private init(handle: OpaquePointer) { self.handle = handle }
    deinit { captures_editor_move_free_v1(handle) }

    static func begin(documentJSON: String, textBoundsJSON: String? = nil, layerID: String,
                      displayScale: Double) throws -> NativeEditorMoveDrag {
        var nativeDrag: OpaquePointer?
        let response = documentJSON.withCString { document in
            layerID.withCString { layer in
                (textBoundsJSON ?? "").withCString { bounds in
                    captures_editor_move_begin_v2(document, textBoundsJSON == nil ? nil : bounds,
                        layer, displayScale, &nativeDrag)
                }
            }
        }
        let owner = nativeDrag.map(NativeEditorMoveDrag.init)
        guard let response else { throw AppBridgeError.invalidResponse }
        defer { captures_settings_free_v1(response) }
        _ = try AppBridge.decode(Data(bytes: response, count: strlen(response)))
        guard let owner else { throw AppBridgeError.invalidResponse }
        owner.textBoundsJSON = textBoundsJSON
        return owner
    }

    func preview(delta: CGPoint) -> NativeEditorResizePreview? {
        var output = CapturesEditorResizePreview()
        let success = (textBoundsJSON ?? "").withCString { bounds in
            captures_editor_move_preview_v2(handle, textBoundsJSON == nil ? nil : bounds,
                CapturesSelectionPoint(x: delta.x, y: delta.y), &output)
        }
        guard success else { return nil }
        return NativeEditorResizePreview(output)
    }
}

/// Display values resolved by Rust, never a replacement for authored document data.
struct NativeAnnotationStyle: Equatable {
    let closed: Bool
    var color: String
    var fill: String?
    var strokeWidth: Double
    var strokeEnabled: Bool
    var dropShadow: Bool
    var shadowColor: String
    var shadowOpacity: Double
    var shadowBlur: Double
    var shadowX: Double
    var shadowY: Double

    init?(_ value: [String: Any]) {
        guard let closed = value["closed"] as? Bool,
              let color = value["color"] as? String,
              let width = value["strokeWidth"] as? Double,
              let stroke = value["strokeEnabled"] as? Bool,
              let enabled = value["dropShadow"] as? Bool,
              let shadow = value["dropShadowStyle"] as? [String: Any],
              let shadowColor = shadow["color"] as? String,
              let opacity = shadow["opacity"] as? Double,
              let blur = shadow["blur"] as? Double,
              let x = shadow["offsetX"] as? Double,
              let y = shadow["offsetY"] as? Double else { return nil }
        self.closed = closed; self.color = color; fill = value["fill"] as? String
        strokeWidth = width; strokeEnabled = stroke; dropShadow = enabled
        self.shadowColor = shadowColor; shadowOpacity = opacity; shadowBlur = blur
        shadowX = x; shadowY = y
    }

    func patch(from original: Self) -> [String: Any] {
        var patch: [String: Any] = [:]
        if color != original.color { patch["color"] = color }
        if strokeWidth != original.strokeWidth { patch["strokeWidth"] = strokeWidth }
        if closed {
            if fill != original.fill { patch["fill"] = fill.map { $0 as Any } ?? NSNull() }
            if strokeEnabled != original.strokeEnabled { patch["strokeEnabled"] = strokeEnabled }
        }
        if dropShadow != original.dropShadow { patch["dropShadow"] = dropShadow }
        if dropShadow {
            var shadow: [String: Any] = [:]
            if shadowColor != original.shadowColor { shadow["color"] = shadowColor }
            if shadowOpacity != original.shadowOpacity { shadow["opacity"] = shadowOpacity }
            if shadowBlur != original.shadowBlur { shadow["blur"] = shadowBlur }
            if shadowX != original.shadowX { shadow["offsetX"] = shadowX }
            if shadowY != original.shadowY { shadow["offsetY"] = shadowY }
            if !shadow.isEmpty { patch["dropShadowStyle"] = shadow }
        }
        return patch
    }
}

struct NativeEditorLayer: Equatable {
    enum Kind: String {
        case image, text, shape, path
    }

    let id: String
    let name: String
    let kind: Kind
    let visible: Bool
    let locked: Bool
    let opacity: Double
    let x: Double
    let y: Double
    /// Image and text box width, image height; nil for other kinds.
    let width: Double?
    let height: Double?
    let rotation: Double
    /// Shipping layer composite (`source-over`, `multiply`, …).
    let blendMode: String
    /// Live row preview as a `data:image/png;base64,…` URL from the shared
    /// session (`layer_thumbnails`); nil shows the kind icon.
    let thumbnail: String?
    let selectionOutline: [CGPoint]?
    let annotation: NativeAnnotationStyle?
    let textStyle: NativeTextStyle?
    /// Shipping Layers-row copy from the snapshot's `layer_rows`
    /// (`captures_app::editor_chrome`), with local fallbacks for older fixtures.
    let rowName: String
    let rowKind: String
    let rowIcon: String
    /// The capture an image layer shows (the opened capture, or one dragged
    /// in from a preview or History), for the "In editor" presence.
    let sourceArtifactID: String?

    init?(_ value: [String: Any], annotation: [String: Any]? = nil,
          textShadow: [String: Any]? = nil,
          selectionOutline: [[String: Any]]? = nil,
          row: [String: Any]? = nil,
          thumbnail: String? = nil) {
        guard let id = value["id"] as? String, !id.isEmpty,
              let rawKind = value["kind"] as? String,
              let kind = Kind(rawValue: rawKind),
              let visible = value["visible"] as? Bool,
              let locked = value["locked"] as? Bool,
              let opacity = value["opacity"] as? NSNumber,
              let x = value["x"] as? NSNumber,
              let y = value["y"] as? NSNumber else { return nil }
        self.id = id; self.kind = kind
        self.visible = visible; self.locked = locked
        self.opacity = opacity.doubleValue; self.x = x.doubleValue; self.y = y.doubleValue
        rotation = (value["rotation"] as? NSNumber)?.doubleValue ?? 0
        width = (value["width"] as? NSNumber)?.doubleValue
        height = kind == .image ? (value["height"] as? NSNumber)?.doubleValue : nil
        blendMode = value["blendMode"] as? String ?? "source-over"
        sourceArtifactID = kind == .image ? value["sourceArtifactId"] as? String : nil
        self.thumbnail = thumbnail
        self.annotation = annotation.flatMap(NativeAnnotationStyle.init)
        if annotation != nil && self.annotation == nil { return nil }
        textStyle = kind == .text ? NativeTextStyle(value, shadow: textShadow) : nil
        if kind == .text && textStyle == nil { return nil }
        if let selectionOutline {
            let points = selectionOutline.compactMap { point -> CGPoint? in
                guard let x = point["x"] as? NSNumber, let y = point["y"] as? NSNumber else { return nil }
                return CGPoint(x: x.doubleValue, y: y.doubleValue)
            }
            guard points.count == 4 else { return nil }
            self.selectionOutline = points
        } else { self.selectionOutline = nil }
        let baseName: String
        switch kind {
        case .image: baseName = (value["name"] as? String) ?? "Image"
        case .text: baseName = "Text"
        case .shape: baseName = "Shape"
        case .path: baseName = "Drawing"
        }
        name = baseName
        rowName = row?["name"] as? String ?? baseName
        rowKind = row?["kind"] as? String ?? Self.fallbackKind(kind)
        rowIcon = row?["icon"] as? String ?? Self.fallbackIcon(kind)
    }

    private static func fallbackKind(_ kind: Kind) -> String {
        switch kind {
        case .image: return "Image"
        case .text: return "Text"
        case .shape: return "Shape"
        case .path: return "Drawing"
        }
    }

    private static func fallbackIcon(_ kind: Kind) -> String {
        switch kind {
        case .image: return "image"
        case .text: return "text"
        case .shape: return "rectangle"
        case .path: return "pen"
        }
    }
}

/// Shared Rust resolves these display values; AppKit never authors defaults.
struct NativeTextShadowStyle: Equatable {
    let color: String
    let opacity: Double
    let blur: Double
    let offsetX: Double
    let offsetY: Double

    init?(_ value: [String: Any]) {
        guard let color = value["color"] as? String,
              let opacity = value["opacity"] as? Double,
              let blur = value["blur"] as? Double,
              let x = value["offsetX"] as? Double,
              let y = value["offsetY"] as? Double else { return nil }
        self.color = color; self.opacity = opacity; self.blur = blur
        offsetX = x; offsetY = y
    }
}

/// Authored text values plus optional resolved shadow controls from Rust.
/// `fontFamily` is not normalized: old drafts retain their own pinned font map.
struct NativeTextStyle: Equatable {
    let text: String
    let fontSize: Double
    let fontFamily: String
    let bold: Bool
    let italic: Bool
    let align: String
    let color: String
    let background: String?
    let roundedBackground: Bool
    let dropShadow: Bool
    let outlined: Bool
    let shadowStyle: NativeTextShadowStyle?

    init?(_ value: [String: Any], shadow: [String: Any]? = nil) {
        guard let text = value["text"] as? String,
              let size = value["fontSize"] as? NSNumber,
              let family = value["fontFamily"] as? String, !family.isEmpty,
              let bold = value["bold"] as? Bool,
              let italic = value["italic"] as? Bool,
              let outlined = value["outlined"] as? Bool,
              let align = value["align"] as? String,
              ["left", "center", "right"].contains(align),
              let color = value["color"] as? String,
              let rounded = value["roundedBackground"] as? Bool else { return nil }
        self.text = text; fontSize = size.doubleValue; fontFamily = family
        self.bold = bold; self.italic = italic; self.align = align; self.color = color
        background = value["background"] as? String; roundedBackground = rounded
        dropShadow = value["dropShadow"] as? Bool ?? false
        self.outlined = outlined
        shadowStyle = shadow.flatMap(NativeTextShadowStyle.init)
        if shadow != nil && shadowStyle == nil { return nil }
    }
}

struct NativeTextPreset: Equatable {
    let id: String
    let label: String
    let fontFamily: String
    let background: String?
    let outlined: Bool
    let roundedBackground: Bool

    init?(_ value: [String: Any]) {
        guard let id = value["id"] as? String, !id.isEmpty,
              let label = value["label"] as? String,
              let family = value["fontFamily"] as? String,
              let outlined = value["outlined"] as? Bool,
              let rounded = value["roundedBackground"] as? Bool else { return nil }
        self.id = id; self.label = label; fontFamily = family
        background = value["background"] as? String
        self.outlined = outlined; roundedBackground = rounded
    }
}

struct NativeActiveTextInput: Equatable {
    let inputID: String
    let layerID: String
    let isNew: Bool

    init?(_ value: [String: Any]) {
        guard let inputID = value["input_id"] as? String, !inputID.isEmpty,
              let layerID = value["layer_id"] as? String, !layerID.isEmpty,
              let isNew = value["is_new"] as? Bool else { return nil }
        self.inputID = inputID; self.layerID = layerID; self.isNew = isNew
    }
}

/// One font menu row: a pinned draft font key and its shipping label.
struct NativeFontFamilyOption: Equatable {
    let key: String
    let label: String
}

struct NativeEditorSnapshot: Equatable {
    let artifactID: String
    let sourceArtifactID: String?
    let originalExportPath: String?
    let initialTextSize: Double
    let initialAnnotationStyle: NativeDrawingStyle?
    let initialArrowStrokeWidth: Double?
    let width: Double
    let height: Double
    let background: String?
    var hasOpaqueBackground: Bool {
        guard let raw = background?.trimmingCharacters(in: .whitespacesAndNewlines),
              raw.hasPrefix("#") else { return false }
        let hex = raw.dropFirst()
        switch hex.count {
        case 3, 6:
            return hex.allSatisfy(\.isHexDigit)
        case 4:
            return hex.allSatisfy(\.isHexDigit) && (hex.last == "f" || hex.last == "F")
        case 8:
            return hex.allSatisfy(\.isHexDigit) && hex.suffix(2).lowercased() == "ff"
        default:
            return false
        }
    }
    let canUndo: Bool
    let canRedo: Bool
    let canPasteLayer: Bool
    let mergeDownIDs: [String]
    let canMergeVisible: Bool
    let canFlatten: Bool
    let unsavedChanges: Bool
    let hasDraft: Bool
    let activeTextInput: NativeActiveTextInput?
    let activeTextLayout: NativeInlineTextLayout?
    let fontFamilies: [String: String]
    /// Shipping font menu order and labels ("Sans serif", …) for `fontFamilies`.
    let fontFamilyOptions: [NativeFontFamilyOption]
    let textStylePresets: [NativeTextPreset]
    /// Shared documents store back-to-front. Native layer panels display front-to-back.
    let layers: [NativeEditorLayer]
    /// Stable, sorted JSON used by pointer-down hit testing without touching the session.
    let documentJSON: String
    /// Ephemeral bounds published with this document, never draft metadata.
    let textBoundsJSON: String?
    /// Curve dots and Curve/Straighten state per line/arrow layer ID.
    let curveHandles: [String: NativeCurveHandles]
    /// Overflow ghost and Expand canvas action per layer past the canvas edge.
    let canvasExpand: [String: NativeCanvasExpand]
    /// Shipping `canTrimEdges`: Trim edges is disabled when false.
    let canTrim: Bool
    /// What the Trim edges hover/focus preview cuts, or nil when nothing on-canvas.
    let trimPreview: NativeTrimPreview?

    init?(_ value: [String: Any]) {
        guard let artifactID = value["artifact_id"] as? String,
              let initialTextSize = value["initial_text_size"] as? NSNumber,
              let document = value["document"] as? [String: Any],
              let width = document["width"] as? NSNumber,
              let height = document["height"] as? NSNumber,
              let canUndo = value["can_undo"] as? Bool,
              let canRedo = value["can_redo"] as? Bool,
              let unsavedChanges = value["unsaved_changes"] as? Bool,
              let hasDraft = value["has_draft"] as? Bool,
              width.doubleValue > 0, height.doubleValue > 0 else { return nil }
        let canPasteLayer: Bool
        if let value = value["can_paste_layer"] {
            guard let parsed = value as? Bool else { return nil }
            canPasteLayer = parsed
        } else {
            canPasteLayer = false
        }
        let elements = document["elements"] as? [[String: Any]] ?? []
        let annotations = value["annotation_controls"] as? [String: [String: Any]] ?? [:]
        let textShadows = value["text_shadow_styles"] as? [String: [String: Any]] ?? [:]
        let outlines = value["selection_outlines"] as? [String: [[String: Any]]] ?? [:]
        let rows = value["layer_rows"] as? [String: [String: Any]] ?? [:]
        let thumbnails = value["layer_thumbnails"] as? [String: String] ?? [:]
        let layers = elements.compactMap { element in
            let id = element["id"] as? String
            return NativeEditorLayer(element, annotation: id.flatMap { annotations[$0] },
                                     textShadow: id.flatMap { textShadows[$0] },
                                     selectionOutline: id.flatMap { outlines[$0] },
                                     row: id.flatMap { rows[$0] },
                                     thumbnail: id.flatMap { thumbnails[$0] })
        }
        guard layers.count == elements.count else { return nil }
        guard let documentData = try? JSONSerialization.data(withJSONObject: document, options: [.sortedKeys]) else {
            return nil
        }
        let originalExportPath: String?
        if let path = value["original_export_path"] as? String, !path.isEmpty {
            originalExportPath = path
        } else if value["original_export_path"] == nil || value["original_export_path"] is NSNull {
            originalExportPath = nil
        } else {
            return nil
        }
        let activeTextInput: NativeActiveTextInput?
        if let value = value["active_text_input"] as? [String: Any] {
            guard let parsed = NativeActiveTextInput(value) else { return nil }
            activeTextInput = parsed
        } else if value["active_text_input"] == nil || value["active_text_input"] is NSNull {
            activeTextInput = nil
        } else {
            return nil
        }
        self.artifactID = artifactID
        self.sourceArtifactID = value["source_artifact_id"] as? String
        self.originalExportPath = originalExportPath
        self.initialTextSize = initialTextSize.doubleValue
        if let style = value["initial_annotation_style"] as? [String: Any] {
            guard let parsed = NativeDrawingStyle(style) else { return nil }
            initialAnnotationStyle = parsed
        } else if value["initial_annotation_style"] == nil {
            // Older host-only fixtures predate this shared snapshot field.
            initialAnnotationStyle = nil
        } else {
            return nil
        }
        if let width = value["initial_arrow_stroke_width"] {
            guard let parsed = width as? NSNumber, !(width is Bool), parsed.doubleValue.isFinite else {
                return nil
            }
            initialArrowStrokeWidth = parsed.doubleValue
        } else {
            initialArrowStrokeWidth = nil
        }
        self.width = width.doubleValue; self.height = height.doubleValue
        self.background = document["background"] as? String
        self.canUndo = canUndo; self.canRedo = canRedo
        self.canPasteLayer = canPasteLayer
        let mergeDownIDs: [String]
        if let raw = value["merge_down_ids"] {
            guard let parsed = raw as? [String] else { return nil }
            mergeDownIDs = parsed
        } else { mergeDownIDs = [] }
        let canMergeVisible: Bool
        if let raw = value["can_merge_visible"] {
            guard let parsed = raw as? Bool else { return nil }
            canMergeVisible = parsed
        } else { canMergeVisible = false }
        let canFlatten: Bool
        if let raw = value["can_flatten"] {
            guard let parsed = raw as? Bool else { return nil }
            canFlatten = parsed
        } else { canFlatten = false }
        self.mergeDownIDs = mergeDownIDs
        self.canMergeVisible = canMergeVisible
        self.canFlatten = canFlatten
        self.unsavedChanges = unsavedChanges; self.hasDraft = hasDraft
        self.activeTextInput = activeTextInput
        if let input = value["active_text_input"] as? [String: Any],
           let layout = input["layout"] as? [String: Any],
           let element = elements.first(where: { $0["id"] as? String == activeTextInput?.layerID }) {
            guard let parsed = NativeInlineTextLayout(element: element, layout: layout) else { return nil }
            activeTextLayout = parsed
        } else {
            activeTextLayout = nil
        }
        let fontFamilies = value["font_families"] as? [String: String] ?? [:]
        self.fontFamilies = fontFamilies
        var options: [NativeFontFamilyOption] = []
        for row in value["font_family_options"] as? [[String: Any]] ?? [] {
            guard let key = row["key"] as? String, let label = row["label"] as? String,
                  fontFamilies[key] != nil else { continue }
            options.append(NativeFontFamilyOption(key: key, label: label))
        }
        // Older payloads without menu rows fall back to pinned keys and names.
        fontFamilyOptions = options.isEmpty
            ? fontFamilies.keys.sorted().map { NativeFontFamilyOption(key: $0, label: fontFamilies[$0]!) }
            : options
        let presets = value["text_style_presets"] as? [[String: Any]] ?? []
        let parsedPresets = presets.compactMap(NativeTextPreset.init)
        guard presets.count == parsedPresets.count else { return nil }
        textStylePresets = parsedPresets.filter { fontFamilies[$0.fontFamily] != nil }
        self.layers = Array(layers.reversed())
        self.documentJSON = String(decoding: documentData, as: UTF8.self)
        if let bounds = value["text_bounds"] {
            guard let data = try? JSONSerialization.data(withJSONObject: bounds, options: [.sortedKeys]) else { return nil }
            textBoundsJSON = String(decoding: data, as: UTF8.self)
        } else {
            textBoundsJSON = nil // Compatibility with older snapshot producers.
        }
        // Older host-only fixtures predate these shared snapshot fields.
        curveHandles = (value["curve_handles"] as? [String: [String: Any]] ?? [:])
            .compactMapValues(NativeCurveHandles.init)
        canvasExpand = (value["canvas_expand"] as? [String: [String: Any]] ?? [:])
            .compactMapValues(NativeCanvasExpand.init)
        // Older host-only fixtures predate `can_trim`; they keep Trim enabled.
        canTrim = value["can_trim"] as? Bool ?? true
        trimPreview = (value["trim_preview"] as? [String: Any]).flatMap { NativeTrimPreview($0) }
    }
}

struct NativeDrawingStyle: Equatable {
    var color: String
    var fill: String?
    var strokeWidth: Double
    var strokeEnabled: Bool
    var dropShadow: Bool

    init?(_ value: [String: Any]) {
        guard let color = value["color"] as? String,
              let width = value["strokeWidth"] as? NSNumber,
              let stroke = value["strokeEnabled"] as? Bool,
              let shadow = value["dropShadow"] as? Bool else { return nil }
        self.color = color
        fill = value["fill"] as? String
        strokeWidth = width.doubleValue
        strokeEnabled = stroke
        dropShadow = shadow
    }

    /// Untouched new-text shadow defaults scaled from the new text size
    /// (`editor_text::new_text_shadow_style`), as shipping's `textDropShadowStyle`.
    static func textDefaultShadow(fontSize: Double) -> NativeTextShadowStyle? {
        (EditorChrome.request(["operation": "text_default_shadow", "font_size": fontSize])
            as? [String: Any]).flatMap(NativeTextShadowStyle.init)
    }

    static func defaultShadow(strokeWidth: Double) throws -> NativeTextShadowStyle {
        guard let response = captures_editor_default_shadow_v1(strokeWidth) else {
            throw AppBridgeError.invalidResponse
        }
        defer { captures_settings_free_v1(response) }
        let result = try AppBridge.decode(Data(bytes: response, count: strlen(response)))
        guard let shadow = NativeTextShadowStyle(result) else { throw AppBridgeError.invalidResponse }
        return shadow
    }
}

enum NativeEditorHitTesting {
    static func hit(documentJSON: String, textBoundsJSON: String? = nil, point: CGPoint, tolerance: Double) throws -> String? {
        let response = documentJSON.withCString { document in
            (textBoundsJSON ?? "").withCString { bounds in
                captures_editor_hit_test_document_v2(document, textBoundsJSON == nil ? nil : bounds,
                    point.x, point.y, tolerance)
            }
        }
        guard let response else { throw AppBridgeError.invalidResponse }
        defer { captures_settings_free_v1(response) }
        let result = try AppBridge.decode(Data(bytes: response, count: strlen(response)))
        if result["hit"] is NSNull { return nil }
        guard let hit = result["hit"] as? String else { throw AppBridgeError.invalidResponse }
        return hit
    }
}

struct EditorPresentation {
    let snapshot: NativeEditorSnapshot
    let image: CGImage
}

/// One worker result: pixels and measured geometry always travel together.
struct EditorDrawingPreview {
    let image: CGImage
    let selectionOutlines: [String: [CGPoint]]
    let guides: [NativeEditorAlignmentGuide]

    init(image: CGImage, geometry: [String: Any]) throws {
        guard let outlines = geometry["selection_outlines"] as? [String: [[String: Any]]],
              let guides = geometry["guides"] as? [[String: Any]] else { throw AppBridgeError.invalidResponse }
        self.image = image
        self.selectionOutlines = try outlines.mapValues { points in
            guard points.count == 4 else { throw AppBridgeError.invalidResponse }
            return try points.map { point in
                guard let x = point["x"] as? Double, let y = point["y"] as? Double,
                      x.isFinite, y.isFinite else { throw AppBridgeError.invalidResponse }
                return CGPoint(x: x, y: y)
            }
        }
        self.guides = try guides.map { guide in
            guard let axis = guide["orientation"] as? String,
                  let position = guide["position"] as? Double, position.isFinite,
                  axis == "vertical" || axis == "horizontal" else { throw AppBridgeError.invalidResponse }
            return NativeEditorAlignmentGuide(orientation: axis == "vertical" ? .vertical : .horizontal,
                                              position: position)
        }
    }
}

struct EditorOutputPresentation {
    let data: Data
    let image: CGImage

    var length: Int { data.count }

    /// Takes ownership of an encoded export handle and its `{length}`
    /// response: copies the bytes, frees both and decodes the image.
    static func decode(exported: OpaquePointer?,
                       response: UnsafeMutablePointer<CChar>?) throws -> EditorOutputPresentation {
        let encoded = try bytes(exported: exported, response: response)
        guard let source = CGImageSourceCreateWithData(encoded as CFData, nil),
              let image = CGImageSourceCreateImageAtIndex(source, 0, [
                  kCGImageSourceShouldCacheImmediately: true,
              ] as CFDictionary) else {
            throw AppBridgeError.invalidResponse
        }
        return EditorOutputPresentation(data: encoded, image: image)
    }

    /// `decode` without decoding the image, for output that is only written
    /// (Copy): saves a full-size decode and its frame-sized buffer.
    static func bytes(exported: OpaquePointer?,
                      response: UnsafeMutablePointer<CChar>?) throws -> Data {
        defer { captures_settings_free_v1(response) }
        guard let response else {
            captures_editor_export_free_v1(exported)
            throw AppBridgeError.invalidResponse
        }
        let result: [String: Any]
        do { result = try AppBridge.decode(Data(bytes: response, count: strlen(response))) }
        catch {
            captures_editor_export_free_v1(exported)
            throw error
        }
        guard let exported, let expectedLength = (result["length"] as? NSNumber)?.intValue else {
            captures_editor_export_free_v1(exported)
            throw AppBridgeError.invalidResponse
        }
        defer { captures_editor_export_free_v1(exported) }
        var bytes = CapturesEditorBytes()
        guard captures_editor_export_bytes_v1(exported, &bytes),
              let pointer = bytes.data, bytes.length == expectedLength else {
            throw AppBridgeError.invalidResponse
        }
        return Data(bytes: pointer, count: bytes.length)
    }
}

struct EditorDecodedImage: Equatable {
    let data: Data
    let width: Int
    let height: Int
    let bytesPerRow: Int
    let name: String
    /// The capture this image was dragged from (a prepared drag file).
    var sourceArtifactID: String?
}

/// Files handed to OS drags by mini previews and History, by capture
/// (shipping `prepared_drag_artifact_id`), so a capture dropped into an editor
/// keeps its "In editor" presence. Main thread only.
enum PreparedDrags {
    private static let maxEntries = 256
    private static var artifacts: [String: String] = [:]
    private static var order: [String] = []
    static func record(path: String, artifactID: String) {
        let key = URL(fileURLWithPath: path).resolvingSymlinksInPath().path
        if artifacts[key] == nil {
            order.append(key)
        }
        artifacts[key] = artifactID
        while order.count > maxEntries {
            let evicted = order.removeFirst()
            artifacts.removeValue(forKey: evicted)
        }
    }
    static func artifactID(for url: URL) -> String? {
        artifacts[url.resolvingSymlinksInPath().path]
    }
}

struct EditorImportPresentation {
    let layerID: String
    let presentation: EditorPresentation
}

/// One export-bar save: the published path, the History entry that the next
/// Save may overwrite (nil when History could not be updated) and the shared
/// status text for it.
struct EditorExportSaved: Equatable {
    let path: String
    let artifactID: String?
    let sizeBytes: UInt64?
    let warning: String?
    let notice: String
}

/// Exact encoded length Save would write, and the size its % change compares to.
struct EditorEstimate: Equatable {
    let bytes: UInt64
    let baselineBytes: UInt64?
}

/// Shared export-bar model (captures_app::editor_export through the C ABI).
/// The target is opaque Rust JSON that is sent back unchanged with each action.
struct NativeExportBar {
    let target: [String: Any]
    let formatLabel: String
    let suffix: String
    let summary: String
    let estimateLabel: String
    let deltaLabel: String?
    let deltaPercent: Int?
    let hint: String
    let hintWarning: Bool
    /// The footer's warning line; empty unless something needs attention.
    let statusHint: String
    let formatRequiresCopy: Bool
    let savingCopy: Bool
    let plan: [String: Any]?
    let error: String?
    /// Save quality rows for the current format (label, description).
    let qualityModes: [(label: String, description: String)]
    /// Compress presets with their per-format descriptions.
    let qualityPresets: [(label: String, description: String, value: UInt64)]
    /// Hover help on Maximum file size.
    let maximumHelp: String
    /// Compress or Maximum: the automatic comparison applies.
    let compresses: Bool

    var stem: String { target["stem"] as? String ?? "" }
    var directory: String { target["directory"] as? String ?? "" }
    var sourcePath: String? { (target["source"] as? [String: Any])?["path"] as? String }
    var planOverwrites: Bool { plan?["kind"] as? String == "overwrite" }
    var planArtifactID: String? { plan?["artifact_id"] as? String }

    init?(_ value: [String: Any]) {
        guard let target = value["target"] as? [String: Any],
              let view = value["view"] as? [String: Any],
              let formatLabel = view["format_label"] as? String,
              let suffix = view["suffix"] as? String,
              let summary = view["summary"] as? String,
              let estimateLabel = view["estimate_label"] as? String,
              let hint = view["hint"] as? String,
              let hintWarning = view["hint_warning"] as? Bool,
              let statusHint = view["status_hint"] as? String,
              let formatRequiresCopy = view["format_requires_copy"] as? Bool,
              let savingCopy = view["saving_copy"] as? Bool else { return nil }
        self.target = target
        self.formatLabel = formatLabel; self.suffix = suffix; self.summary = summary
        self.estimateLabel = estimateLabel
        let delta = view["delta"] as? [String: Any]
        deltaLabel = delta?["label"] as? String
        deltaPercent = (delta?["percent"] as? NSNumber)?.intValue
        self.hint = hint; self.hintWarning = hintWarning; self.statusHint = statusHint
        self.formatRequiresCopy = formatRequiresCopy; self.savingCopy = savingCopy
        plan = view["plan"] as? [String: Any]
        error = view["error"] as? String
        func choices(_ key: String) -> [[String: Any]] { view[key] as? [[String: Any]] ?? [] }
        qualityModes = choices("quality_modes").compactMap { choice -> (label: String, description: String)? in
            guard let label = choice["label"] as? String else { return nil }
            return (label, choice["description"] as? String ?? "")
        }
        qualityPresets = choices("quality_presets").compactMap {
            choice -> (label: String, description: String, value: UInt64)? in
            guard let label = choice["label"] as? String,
                  let value = (choice["value"] as? NSNumber)?.uint64Value else { return nil }
            return (label, choice["description"] as? String ?? "", value)
        }
        maximumHelp = view["maximum_help"] as? String ?? ""
        compresses = view["compresses"] as? Bool ?? false
    }

    static func present(_ request: [String: Any]) throws -> NativeExportBar {
        let data = try JSONSerialization.data(withJSONObject: request, options: [.sortedKeys])
        let response = String(decoding: data, as: UTF8.self).withCString {
            captures_editor_export_bar_v1($0)
        }
        guard let response else { throw AppBridgeError.invalidResponse }
        defer { captures_settings_free_v1(response) }
        let result = try AppBridge.decode(Data(bytes: response, count: strlen(response)))
        guard let bar = NativeExportBar(result) else { throw AppBridgeError.invalidResponse }
        return bar
    }
}

enum EditorSavePresentation: Equatable {
    case saved(path: String)
    case savedWithoutHistory(path: String, warning: String)
}

struct EditorTerminationTextInput: Equatable {
    let inputID: String
    let text: String
    let commit: Bool
}

struct EditorTerminationFailure: LocalizedError {
    let cause: Error
    let acceptedPresentation: EditorPresentation?

    var errorDescription: String? { cause.localizedDescription }
}

/// Independently retained immutable Rust pixels. The CGImage provider retains
/// this frame, so draws may safely finish after a later edit or session close.
final class NativeEditorFrame {
    private let handle: OpaquePointer

    init(handle: OpaquePointer) { self.handle = handle }
    deinit { captures_editor_frame_free_v1(handle) }

    func image(opaque: Bool = false) throws -> CGImage {
        var pixels = CapturesRegionPixels()
        guard captures_editor_frame_pixels_v1(handle, &pixels),
              let data = pixels.data, pixels.width > 0, pixels.height > 0 else {
            throw AppBridgeError.invalidResponse
        }
        let retained = Unmanaged.passRetained(self)
        guard let provider = CGDataProvider(dataInfo: retained.toOpaque(), data: data,
            size: pixels.length, releaseData: { info, _, _ in
                if let info { Unmanaged<NativeEditorFrame>.fromOpaque(info).release() }
            }) else {
            retained.release(); throw AppBridgeError.invalidResponse
        }
        let alphaInfo: CGImageAlphaInfo = opaque ? .noneSkipLast : .last
        guard let image = CGImage(width: Int(pixels.width), height: Int(pixels.height),
            bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: pixels.bytes_per_row,
            space: CGColorSpace(name: CGColorSpace.sRGB)!,
            bitmapInfo: CGBitmapInfo(rawValue: alphaInfo.rawValue),
            provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent)
        else { throw AppBridgeError.invalidResponse }
        return image
    }

    /// Encode exactly as Save would, off the session queue. No I/O.
    func estimate(_ request: [String: Any]) throws -> EditorEstimate {
        let data = try JSONSerialization.data(withJSONObject: request, options: [.sortedKeys])
        let response = String(decoding: data, as: UTF8.self).withCString {
            captures_editor_estimate_v1(handle, $0)
        }
        guard let response else { throw AppBridgeError.invalidResponse }
        defer { captures_settings_free_v1(response) }
        let result = try AppBridge.decode(Data(bytes: response, count: strlen(response)))
        guard let bytes = (result["bytes"] as? NSNumber)?.uint64Value else {
            throw AppBridgeError.invalidResponse
        }
        return EditorEstimate(bytes: bytes,
                              baselineBytes: (result["baseline_bytes"] as? NSNumber)?.uint64Value)
    }

    /// The automatic before/after comparison's After side: this frame encoded
    /// exactly as Save would, off the session queue. No I/O.
    func compare(_ options: [String: Any]) throws -> EditorOutputPresentation {
        let data = try JSONSerialization.data(withJSONObject: options, options: [.sortedKeys])
        var response: UnsafeMutablePointer<CChar>?
        let exported = String(decoding: data, as: UTF8.self).withCString {
            captures_editor_frame_encode_v1(handle, $0, &response)
        }
        return try EditorOutputPresentation.decode(exported: exported, response: response)
    }
}

/// Independently retained Copy generation, like an immutable editor frame.
final class NativeEditorLayerClipboard {
    fileprivate let handle: OpaquePointer?
    init(handle: OpaquePointer? = nil) { self.handle = handle }
    deinit { if let handle { captures_editor_layer_clipboard_free_v1(handle) } }
}

private final class NativeEditorSession {
    private let handle: OpaquePointer
    /// The last presented document's `hasOpaqueBackground`. Read and written
    /// only on the worker's serial queue, as every session call is.
    private var opaqueBackground = false

    private init(handle: OpaquePointer) { self.handle = handle }
    deinit { captures_editor_free_v1(handle) }

    static func open(historyRoot: String, draftsRoot: String,
                     artifactID: String, sourceArtifactID: String? = nil) throws -> (NativeEditorSession, NativeEditorSnapshot) {
        var request: [String: Any] = [
            "history_root": historyRoot, "drafts_root": draftsRoot,
            "artifact_id": artifactID,
        ]
        request["source_artifact_id"] = sourceArtifactID
        let data = try JSONSerialization.data(withJSONObject: request, options: [.sortedKeys])
        var response: UnsafeMutablePointer<CChar>?
        let handle = String(decoding: data, as: UTF8.self).withCString {
            captures_editor_open_v1($0, &response)
        }
        defer { captures_settings_free_v1(response) }
        do {
            guard let response else { throw AppBridgeError.invalidResponse }
            let result = try AppBridge.decode(Data(bytes: response, count: strlen(response)))
            guard let handle, let snapshot = NativeEditorSnapshot(result) else {
                throw AppBridgeError.invalidResponse
            }
            return (NativeEditorSession(handle: handle), snapshot)
        } catch {
            captures_editor_free_v1(handle)
            throw error
        }
    }

    func request(_ object: [String: Any]) throws -> NativeEditorSnapshot {
        let data = try JSONSerialization.data(withJSONObject: object, options: [.sortedKeys])
        let response = String(decoding: data, as: UTF8.self).withCString {
            captures_editor_request_v1(handle, $0)
        }
        guard let response else { throw AppBridgeError.invalidResponse }
        defer { captures_settings_free_v1(response) }
        let result = try AppBridge.decode(Data(bytes: response, count: strlen(response)))
        guard let snapshot = NativeEditorSnapshot(result) else { throw AppBridgeError.invalidResponse }
        return snapshot
    }

    func layerClipboard() -> NativeEditorLayerClipboard? {
        captures_editor_layer_clipboard_v1(handle).map { NativeEditorLayerClipboard(handle: $0) }
    }

    func pasteLayer(_ clipboard: NativeEditorLayerClipboard, request: [String: Any]) throws -> NativeEditorSnapshot {
        let data = try JSONSerialization.data(withJSONObject: request, options: [.sortedKeys])
        let response = String(decoding: data, as: UTF8.self).withCString {
            captures_editor_paste_layer_v1(handle, clipboard.handle, $0)
        }
        guard let response else { throw AppBridgeError.invalidResponse }
        defer { captures_settings_free_v1(response) }
        let result = try AppBridge.decode(Data(bytes: response, count: strlen(response)))
        guard let snapshot = NativeEditorSnapshot(result) else { throw AppBridgeError.invalidResponse }
        return snapshot
    }

    func presentation(_ snapshot: NativeEditorSnapshot) throws -> EditorPresentation {
        guard let handle = captures_editor_frame_v1(handle) else {
            throw AppBridgeError.invalidResponse
        }
        let frame = NativeEditorFrame(handle: handle)
        opaqueBackground = snapshot.hasOpaqueBackground
        return EditorPresentation(snapshot: snapshot,
                                  image: try frame.image(opaque: snapshot.hasOpaqueBackground))
    }

    /// The Wand loupe at a document point, or nil off every visible image.
    func wandLoupe(at point: CGPoint) throws -> NativeWandLoupe? {
        guard let response = captures_editor_wand_loupe_v1(handle, Double(point.x), Double(point.y)) else {
            throw AppBridgeError.invalidResponse
        }
        defer { captures_settings_free_v1(response) }
        guard let envelope = try JSONSerialization.jsonObject(
                with: Data(bytes: response, count: strlen(response))) as? [String: Any],
              let ok = envelope["ok"] as? Bool else { throw AppBridgeError.invalidResponse }
        guard ok else { throw AppBridgeError.backend(envelope["error"] as? String ?? "Wand loupe failed.") }
        guard let result = envelope["result"] as? [String: Any] else { return nil }
        guard let loupe = NativeWandLoupe(result) else { throw AppBridgeError.invalidResponse }
        return loupe
    }

    func previewDrawing(_ object: [String: Any]) throws -> EditorDrawingPreview {
        let data = try JSONSerialization.data(withJSONObject: object, options: [.sortedKeys])
        var response: UnsafeMutablePointer<CChar>?
        let handle = String(decoding: data, as: UTF8.self).withCString {
            captures_editor_preview_drawing_v1(self.handle, $0, &response)
        }
        let frame = handle.map(NativeEditorFrame.init(handle:))
        defer { captures_settings_free_v1(response) }
        guard let response else { throw AppBridgeError.invalidResponse }
        let geometry = try AppBridge.decode(Data(bytes: response, count: strlen(response)))
        guard let frame else { throw AppBridgeError.invalidResponse }
        // Opaque like the committed frame, so Core Animation shows each drag
        // step without a premultiplied 4K copy. Erase/Restore previews the
        // candidate, whose background the session clears to transparent.
        let opaque = opaqueBackground && (object["operation"] as? String) != "paint_image_background"
        return try EditorDrawingPreview(image: frame.image(opaque: opaque), geometry: geometry)
    }

    /// A previewed gesture ended without an edit: free the frames the
    /// session kept for its next preview.
    func endPreview() {
        captures_editor_end_preview_v1(handle)
    }

    func encode(_ options: [String: Any]) throws -> Data {
        let data = try JSONSerialization.data(withJSONObject: options, options: [.sortedKeys])
        var response: UnsafeMutablePointer<CChar>?
        let exported = String(decoding: data, as: UTF8.self).withCString {
            captures_editor_encode_v1(handle, $0, &response)
        }
        return try EditorOutputPresentation.bytes(exported: exported, response: response)
    }

    /// Retain the current immutable frame without copying pixels.
    func frame() -> NativeEditorFrame? {
        guard let frame = captures_editor_frame_v1(handle) else { return nil }
        return NativeEditorFrame(handle: frame)
    }

    /// Publish exactly as an export-bar plan says (overwrite or new file).
    func saveExport(_ request: [String: Any]) throws -> EditorExportSaved {
        let data = try JSONSerialization.data(withJSONObject: request, options: [.sortedKeys])
        let response = String(decoding: data, as: UTF8.self).withCString {
            captures_editor_save_v1(handle, $0)
        }
        guard let response else { throw AppBridgeError.invalidResponse }
        defer { captures_settings_free_v1(response) }
        let result = try AppBridge.decode(Data(bytes: response, count: strlen(response)))
        guard let status = result["status"] as? String,
              let path = result["path"] as? String, !path.isEmpty,
              let notice = result["notice"] as? String else { throw AppBridgeError.invalidResponse }
        switch status {
        case "saved":
            guard let artifact = result["artifact"] as? [String: Any],
                  let entry = artifact["entry"] as? [String: Any],
                  let id = entry["id"] as? String else { throw AppBridgeError.invalidResponse }
            return EditorExportSaved(path: path, artifactID: id,
                                     sizeBytes: (entry["size_bytes"] as? NSNumber)?.uint64Value,
                                     warning: nil, notice: notice)
        case "saved_without_history":
            guard let warning = result["warning"] as? String, !warning.isEmpty else {
                throw AppBridgeError.invalidResponse
            }
            return EditorExportSaved(path: path, artifactID: nil, sizeBytes: nil,
                                     warning: warning, notice: notice)
        default:
            throw AppBridgeError.invalidResponse
        }
    }

    func saveNew(_ request: [String: Any]) throws -> EditorSavePresentation {
        try save(request) { handle, json in captures_editor_save_new_v1(handle, json) }
    }

    func saveOriginal(_ request: [String: Any]) throws -> EditorSavePresentation {
        try save(request) { handle, json in captures_editor_save_original_v1(handle, json) }
    }

    private func save(_ request: [String: Any],
                      operation: (OpaquePointer, UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?) throws
        -> EditorSavePresentation {
        let data = try JSONSerialization.data(withJSONObject: request, options: [.sortedKeys])
        let response = String(decoding: data, as: UTF8.self).withCString {
            operation(handle, $0)
        }
        guard let response else { throw AppBridgeError.invalidResponse }
        defer { captures_settings_free_v1(response) }
        let result = try AppBridge.decode(Data(bytes: response, count: strlen(response)))
        guard let status = result["status"] as? String,
              let path = result["path"] as? String, !path.isEmpty else {
            throw AppBridgeError.invalidResponse
        }
        switch status {
        case "saved":
            guard result["artifact"] is [String: Any] else { throw AppBridgeError.invalidResponse }
            return .saved(path: path)
        case "saved_without_history":
            guard let warning = result["warning"] as? String, !warning.isEmpty else {
                throw AppBridgeError.invalidResponse
            }
            return .savedWithoutHistory(path: path, warning: warning)
        default:
            throw AppBridgeError.invalidResponse
        }
    }

    func importImages(_ images: [EditorDecodedImage], selectedID: String?, point: CGPoint? = nil) throws
        -> EditorImportPresentation {
        var request: [String: Any] = ["names": images.map(\.name)]
        if images.contains(where: { $0.sourceArtifactID != nil }) {
            request["source_artifact_ids"] = images.map { $0.sourceArtifactID ?? NSNull() as Any }
        }
        if let selectedID { request["selected_id"] = selectedID }
        // A drop sample places the image where the drop guide showed.
        if let point { request["point"] = ["x": Double(point.x), "y": Double(point.y)] }
        let requestData = try JSONSerialization.data(withJSONObject: request, options: [.sortedKeys])
        // Immutable NSData keeps every pointer valid for the synchronous batch
        // call, without nesting one withUnsafeBytes closure per clipboard item.
        let buffers = images.map { $0.data as NSData }
        let pixels = try zip(images, buffers).map { image, buffer -> CapturesRegionPixels in
            guard let width = UInt32(exactly: image.width), let height = UInt32(exactly: image.height),
                  width > 0, height > 0 else { throw AppBridgeError.invalidResponse }
            return CapturesRegionPixels(
                data: buffer.bytes.assumingMemoryBound(to: UInt8.self), length: buffer.length,
                width: width, height: height,
                bytes_per_row: image.bytesPerRow)
        }
        let result: [String: Any] = try withExtendedLifetime(buffers) {
            try pixels.withUnsafeBufferPointer { descriptors in
                let response = String(decoding: requestData, as: UTF8.self).withCString {
                    captures_editor_import_images_v1(handle, descriptors.baseAddress, descriptors.count, $0)
                }
                guard let response else { throw AppBridgeError.invalidResponse }
                defer { captures_settings_free_v1(response) }
                return try AppBridge.decode(Data(bytes: response, count: strlen(response)))
            }
        }
        guard let layerID = result["layer_id"] as? String,
              let snapshotValue = result["snapshot"] as? [String: Any],
              let snapshot = NativeEditorSnapshot(snapshotValue) else {
            throw AppBridgeError.invalidResponse
        }
        return EditorImportPresentation(layerID: layerID,
            presentation: try presentation(snapshot))
    }
}

protocol EditorWorking: AnyObject {
    func copyLayer(_ request: [String: Any], completion: @escaping (Result<(EditorPresentation, NativeEditorLayerClipboard), Error>) -> Void)
    func pasteLayer(_ clipboard: NativeEditorLayerClipboard, request: [String: Any],
                    completion: @escaping (Result<EditorPresentation, Error>) -> Void)
    func open(historyRoot: String, draftsRoot: String, artifactID: String,
              completion: @escaping (Result<EditorPresentation, Error>) -> Void)
    func open(historyRoot: String, draftsRoot: String, artifactID: String, sourceArtifactID: String?,
              completion: @escaping (Result<EditorPresentation, Error>) -> Void)
    func request(_ object: [String: Any],
                 completion: @escaping (Result<EditorPresentation, Error>) -> Void)
    func previewDrawing(_ object: [String: Any],
                        completion: @escaping (Result<EditorDrawingPreview, Error>) -> Void)
    /// A previewed gesture ended without an edit (Escape, or released under
    /// the drag threshold): free what the session kept for the next preview.
    func endPreview()
    /// The edited frame's encoded bytes (Copy), without decoding them again.
    func encode(_ options: [String: Any],
                completion: @escaping (Result<Data, Error>) -> Void)
    func saveNew(_ request: [String: Any],
                 completion: @escaping (Result<EditorSavePresentation, Error>) -> Void)
    func saveOriginal(_ request: [String: Any],
                      completion: @escaping (Result<EditorSavePresentation, Error>) -> Void)
    func save(_ request: [String: Any],
              completion: @escaping (Result<EditorExportSaved, Error>) -> Void)
    func estimate(_ request: [String: Any],
                  completion: @escaping (Result<EditorEstimate, Error>) -> Void)
    /// Encode the published frame for the automatic comparison, off the
    /// session queue like `estimate`.
    func compare(_ options: [String: Any],
                 completion: @escaping (Result<EditorOutputPresentation, Error>) -> Void)
    func importImage(_ image: EditorDecodedImage, selectedID: String?, point: CGPoint?,
                     completion: @escaping (Result<EditorImportPresentation, Error>) -> Void)
    func importImages(_ images: [EditorDecodedImage], selectedID: String?, point: CGPoint?,
                      completion: @escaping (Result<EditorImportPresentation, Error>) -> Void)
    /// Read-only Wand loupe sample at a document point on the session queue;
    /// nil off every visible image or on failure.
    func wandLoupe(at point: CGPoint, completion: @escaping (NativeWandLoupe?) -> Void)
    /// Shipping's debounced draft autosave (`captures_app::editor_session::
    /// DraftAutosave`): saves behind accepted edits on the session queue and
    /// returns the saved snapshot, without rendering a frame.
    func autosaveDraft(completion: @escaping (Result<NativeEditorSnapshot, Error>) -> Void)
    func close()
    func prepareForTermination(textInput: EditorTerminationTextInput?) -> Result<Void, Error>
}

extension EditorWorking {
    func open(historyRoot: String, draftsRoot: String, artifactID: String, sourceArtifactID: String?,
              completion: @escaping (Result<EditorPresentation, Error>) -> Void) {
        open(historyRoot: historyRoot, draftsRoot: draftsRoot, artifactID: artifactID, completion: completion)
    }
    /// Workers without a session (test fixtures) keep no preview frames.
    func endPreview() {}
    /// Workers without a session (test fixtures) show no loupe.
    func wandLoupe(at point: CGPoint, completion: @escaping (NativeWandLoupe?) -> Void) {
        completion(nil)
    }
}

/// The opaque mutable session never leaves this queue. Frame ownership is split
/// before delivery to AppKit and remains valid independently of the session.
final class EditorWorker: EditorWorking {
    func copyLayer(_ request: [String: Any], completion: @escaping (Result<(EditorPresentation, NativeEditorLayerClipboard), Error>) -> Void) {
        let storage = storage
        Self.queue.async {
            let result = Result { () throws -> (EditorPresentation, NativeEditorLayerClipboard) in
                guard let session = storage.session else { throw AppBridgeError.invalidResponse }
                let snapshot = try session.request(request)
                guard let clipboard = session.layerClipboard() else { throw AppBridgeError.invalidResponse }
                storage.snapshot = snapshot
                return (try session.presentation(snapshot), clipboard)
            }
            DispatchQueue.main.async { completion(result) }
        }
    }

    func pasteLayer(_ clipboard: NativeEditorLayerClipboard, request: [String: Any],
                    completion: @escaping (Result<EditorPresentation, Error>) -> Void) {
        let storage = storage
        Self.queue.async {
            let result = Result { () throws -> EditorPresentation in
                guard let session = storage.session else { throw AppBridgeError.invalidResponse }
                let snapshot = try session.pasteLayer(clipboard, request: request)
                storage.snapshot = snapshot
                return try session.presentation(snapshot)
            }
            DispatchQueue.main.async { completion(result) }
        }
    }

    private static let queue = DispatchQueue(label: "es.captures.native.editor",
                                             qos: .userInitiated)
    /// Size estimates encode retained frames here, never on the session queue.
    private static let estimateQueue = DispatchQueue(label: "es.captures.native.editor-estimate",
                                                     qos: .utility)
    private final class Storage {
        var session: NativeEditorSession?
        var snapshot: NativeEditorSnapshot?
    }
    private let storage = Storage()

    deinit {
        let storage = storage
        Self.queue.async { storage.snapshot = nil; storage.session = nil }
    }

    func open(historyRoot: String, draftsRoot: String, artifactID: String,
              completion: @escaping (Result<EditorPresentation, Error>) -> Void) {
        open(historyRoot: historyRoot, draftsRoot: draftsRoot, artifactID: artifactID,
             sourceArtifactID: nil, completion: completion)
    }

    func open(historyRoot: String, draftsRoot: String, artifactID: String, sourceArtifactID: String?,
              completion: @escaping (Result<EditorPresentation, Error>) -> Void) {
        let storage = storage
        Self.queue.async {
            let result = Result { () throws -> EditorPresentation in
                storage.session = nil; storage.snapshot = nil
                let (session, snapshot) = try NativeEditorSession.open(
                    historyRoot: historyRoot, draftsRoot: draftsRoot, artifactID: artifactID,
                    sourceArtifactID: sourceArtifactID)
                storage.session = session; storage.snapshot = snapshot
                return try session.presentation(snapshot)
            }
            DispatchQueue.main.async { completion(result) }
        }
    }

    func request(_ object: [String: Any],
                 completion: @escaping (Result<EditorPresentation, Error>) -> Void) {
        let storage = storage
        Self.queue.async {
            let result = Result { () throws -> EditorPresentation in
                guard let session = storage.session else {
                    throw AppBridgeError.backend("The screenshot editor is closed.")
                }
                let snapshot = try session.request(object)
                storage.snapshot = snapshot
                return try session.presentation(snapshot)
            }
            DispatchQueue.main.async { completion(result) }
        }
    }

    func previewDrawing(_ object: [String: Any],
                        completion: @escaping (Result<EditorDrawingPreview, Error>) -> Void) {
        let storage = storage
        Self.queue.async {
            let result = Result { () throws -> EditorDrawingPreview in
                guard let session = storage.session else {
                    throw AppBridgeError.backend("The screenshot editor is closed.")
                }
                return try session.previewDrawing(object)
            }
            DispatchQueue.main.async { completion(result) }
        }
    }

    func endPreview() {
        let storage = storage
        Self.queue.async { storage.session?.endPreview() }
    }

    func wandLoupe(at point: CGPoint, completion: @escaping (NativeWandLoupe?) -> Void) {
        let storage = storage
        Self.queue.async {
            let loupe = (try? storage.session?.wandLoupe(at: point)) ?? nil
            DispatchQueue.main.async { completion(loupe) }
        }
    }

    func encode(_ options: [String: Any],
                completion: @escaping (Result<Data, Error>) -> Void) {
        let storage = storage
        Self.queue.async {
            let result = Result { () throws -> Data in
                guard let session = storage.session else {
                    throw AppBridgeError.backend("The screenshot editor is closed.")
                }
                guard storage.snapshot?.activeTextInput == nil else {
                    throw AppBridgeError.backend("Finish or cancel inline text before copying or exporting.")
                }
                return try session.encode(options)
            }
            DispatchQueue.main.async { completion(result) }
        }
    }

    func saveNew(_ request: [String: Any],
                 completion: @escaping (Result<EditorSavePresentation, Error>) -> Void) {
        let storage = storage
        Self.queue.async {
            let result = Result { () throws -> EditorSavePresentation in
                guard let session = storage.session else {
                    throw AppBridgeError.backend("The screenshot editor is closed.")
                }
                guard storage.snapshot?.activeTextInput == nil else {
                    throw AppBridgeError.backend("Finish or cancel inline text before saving a copy.")
                }
                return try session.saveNew(request)
            }
            DispatchQueue.main.async { completion(result) }
        }
    }

    func saveOriginal(_ request: [String: Any],
                      completion: @escaping (Result<EditorSavePresentation, Error>) -> Void) {
        let storage = storage
        Self.queue.async {
            let result = Result { () throws -> EditorSavePresentation in
                guard let session = storage.session else {
                    throw AppBridgeError.backend("The screenshot editor is closed.")
                }
                guard storage.snapshot?.activeTextInput == nil else {
                    throw AppBridgeError.backend("Finish or cancel inline text before replacing the original.")
                }
                return try session.saveOriginal(request)
            }
            DispatchQueue.main.async { completion(result) }
        }
    }

    func save(_ request: [String: Any],
              completion: @escaping (Result<EditorExportSaved, Error>) -> Void) {
        let storage = storage
        Self.queue.async {
            let result = Result { () throws -> EditorExportSaved in
                guard let session = storage.session else {
                    throw AppBridgeError.backend("The screenshot editor is closed.")
                }
                guard storage.snapshot?.activeTextInput == nil else {
                    throw AppBridgeError.backend("Finish or cancel inline text before saving.")
                }
                return try session.saveExport(request)
            }
            DispatchQueue.main.async { completion(result) }
        }
    }

    func estimate(_ request: [String: Any],
                  completion: @escaping (Result<EditorEstimate, Error>) -> Void) {
        let storage = storage
        Self.queue.async {
            // Only retain the published frame here; encoding runs elsewhere so
            // estimates never delay accepted edits.
            let frame = storage.session?.frame()
            Self.estimateQueue.async {
                let result = Result { () throws -> EditorEstimate in
                    guard let frame else {
                        throw AppBridgeError.backend("The screenshot editor is closed.")
                    }
                    return try frame.estimate(request)
                }
                DispatchQueue.main.async { completion(result) }
            }
        }
    }

    func compare(_ options: [String: Any],
                 completion: @escaping (Result<EditorOutputPresentation, Error>) -> Void) {
        let storage = storage
        Self.queue.async {
            let frame = storage.session?.frame()
            Self.estimateQueue.async {
                let result = Result { () throws -> EditorOutputPresentation in
                    guard let frame else {
                        throw AppBridgeError.backend("The screenshot editor is closed.")
                    }
                    return try frame.compare(options)
                }
                DispatchQueue.main.async { completion(result) }
            }
        }
    }

    func importImage(_ image: EditorDecodedImage, selectedID: String?, point: CGPoint?,
                     completion: @escaping (Result<EditorImportPresentation, Error>) -> Void) {
        importImages([image], selectedID: selectedID, point: point, completion: completion)
    }

    func importImages(_ images: [EditorDecodedImage], selectedID: String?, point: CGPoint?,
                      completion: @escaping (Result<EditorImportPresentation, Error>) -> Void) {
        let storage = storage
        Self.queue.async {
            let result = Result { () throws -> EditorImportPresentation in
                guard let session = storage.session else {
                    throw AppBridgeError.backend("The screenshot editor is closed.")
                }
                guard storage.snapshot?.activeTextInput == nil else {
                    throw AppBridgeError.backend("Finish or cancel inline text before importing an image.")
                }
                let imported = try session.importImages(images, selectedID: selectedID, point: point)
                storage.snapshot = imported.presentation.snapshot
                return imported
            }
            DispatchQueue.main.async { completion(result) }
        }
    }

    func autosaveDraft(completion: @escaping (Result<NativeEditorSnapshot, Error>) -> Void) {
        let storage = storage
        Self.queue.async {
            let result = Result { () throws -> NativeEditorSnapshot in
                guard let session = storage.session else {
                    throw AppBridgeError.backend("The screenshot editor is closed.")
                }
                let snapshot = try session.request(["operation": "autosave_draft",
                                                    "updated_at_ms": Self.timestamp()])
                storage.snapshot = snapshot
                return snapshot
            }
            DispatchQueue.main.async { completion(result) }
        }
    }

    func close() {
        let storage = storage
        Self.queue.async {
            storage.snapshot = nil
            storage.session = nil
        }
    }

    /// Called on AppKit's termination path. It waits behind every accepted edit,
    /// saves the newest state, and frees only after that save succeeds.
    func prepareForTermination(textInput: EditorTerminationTextInput? = nil) -> Result<Void, Error> {
        let storage = storage
        return Self.queue.sync {
            guard let session = storage.session else { return .success(()) }
            do {
                if let textInput {
                    if textInput.commit {
                        storage.snapshot = try session.request([
                            "operation": "update_text_input",
                            "input_id": textInput.inputID,
                            "text": textInput.text,
                        ])
                    }
                    storage.snapshot = try session.request([
                        "operation": "finish_text_input",
                        "input_id": textInput.inputID,
                        "commit": textInput.commit,
                    ])
                }
                guard storage.snapshot?.activeTextInput == nil else {
                    throw AppBridgeError.backend("Inline text did not finish before quitting.")
                }
                if storage.snapshot?.unsavedChanges == true {
                    storage.snapshot = try session.request([
                        "operation": "autosave_draft",
                        "updated_at_ms": Self.timestamp(),
                    ])
                }
                storage.snapshot = nil; storage.session = nil
                return .success(())
            } catch {
                let acceptedPresentation = storage.snapshot.flatMap { try? session.presentation($0) }
                return .failure(EditorTerminationFailure(cause: error,
                    acceptedPresentation: acceptedPresentation))
            }
        }
    }

    static func flush() { queue.sync {} }
    static func timestamp(_ date: Date = Date()) -> UInt64 {
        UInt64(max(0, date.timeIntervalSince1970 * 1_000))
    }
}
