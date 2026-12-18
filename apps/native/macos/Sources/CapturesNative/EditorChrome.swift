import AppKit
import CCapturesSettings

/// Shipping screenshot-editor chrome copy and rules from
/// `captures-app::editor_chrome` (`captures_editor_chrome_v1`), shared with
/// the wgpu host: header, tool rail, Shapes and Layers copy, icon names, the
/// 1040pt header rule and the Recenter offscreen test.
enum EditorChrome {
    struct Tool {
        let key: String
        let icon: String
        let label: String
        /// Accessible name and tooltip, e.g. "Select & move (V)".
        let name: String
    }

    struct HeaderLayout: Equatable {
        let showHistory: Bool
        let sliderWidth: CGFloat
        let presetWidth: CGFloat
    }

    /// The `result` of one request, or nil for an error envelope.
    static func request(_ object: [String: Any]) -> Any? {
        guard let data = try? SafeJSON.data(withJSONObject: object) else { return nil }
        let response = String(decoding: data, as: UTF8.self).withCString {
            captures_editor_chrome_v1($0)
        }
        guard let response else { return nil }
        defer { captures_settings_free_v1(response) }
        guard let envelope = try? JSONSerialization.jsonObject(
                with: Data(bytes: response, count: strlen(response))) as? [String: Any],
              envelope["ok"] as? Bool == true else { return nil }
        return envelope["result"]
    }

    static let copy: [String: Any] = request(["operation": "copy"]) as? [String: Any] ?? [:]

    /// A copy string such as `text("header", "fit_tooltip")`.
    static func text(_ group: String, _ key: String) -> String {
        (copy[group] as? [String: Any])?[key] as? String ?? ""
    }

    static func metric(_ key: String) -> CGFloat {
        CGFloat(((copy["metrics"] as? [String: Any])?[key] as? NSNumber)?.doubleValue ?? 0)
    }

    private static func tools(_ key: String) -> [Tool] {
        (copy[key] as? [[String: Any]] ?? []).compactMap { item in
            guard let key = item["key"] as? String, let icon = item["icon"] as? String,
                  let label = item["label"] as? String, let name = item["name"] as? String else { return nil }
            return Tool(key: key, icon: icon, label: label, name: name)
        }
    }

    static let rail = tools("rail")
    static let shapes = tools("shapes")

    /// Shipping `LAYER_BLEND_MODE_OPTIONS` (`captures_app::editor_layers`).
    static let blendModes: [(value: String, label: String)] =
        (copy["blend_modes"] as? [[String: Any]] ?? []).compactMap { item in
            guard let value = item["value"] as? String, let label = item["label"] as? String else { return nil }
            return (value, label)
        }

    /// Shipping layer ⋯ popover copy, such as `layerMenu("bring_front")`.
    static func layerMenu(_ key: String) -> String { text("layer_menu", key) }

    /// Shipping inspector Width/Height/X/Y copy, such as `layerGeometry("x_label")`.
    static func layerGeometry(_ key: String) -> String { text("layer_geometry", key) }

    static func headerLayout(width: CGFloat) -> HeaderLayout {
        // Matches `captures_app::editor_chrome::header_layout` (`COMPACT_WIDTH = 1040`)
        // directly in Swift to avoid JSON FFI round-trips on every resize frame.
        let compact = Double(width) <= 1040.0
        return HeaderLayout(
            showHistory: !compact,
            sliderWidth: compact ? 72 : 92,
            presetWidth: compact ? 72 : 76)
    }

    static func shapesTooltip(_ current: String) -> String {
        request(["operation": "shapes_tooltip", "current": current]) as? String ?? "Shapes"
    }

    /// The inspector heading for a tool key (rail keys, shape keys, or
    /// "pen"/"wand"/"erase"/"restore"), like shipping's `toolLabel`.
    static func toolLabel(_ key: String) -> String {
        request(["operation": "tool_label", "key": key]) as? String ?? "Properties"
    }

    static func zoomLabel(_ percent: Double) -> String {
        request(["operation": "zoom_label", "percent": percent]) as? String ?? "\(percent)%"
    }

    /// Shipping shows Recenter only while pan leaves the canvas mostly off screen.
    static func canvasOffscreen(viewport: NSRect, canvas: NSRect) -> Bool {
        // Matches `captures_app::editor_chrome::canvas_mostly_offscreen` directly
        // in Swift to avoid JSON FFI round-trips at 60–120 Hz during pan/zoom.
        let vx = Double(viewport.minX), vy = Double(viewport.minY)
        let vw = Double(viewport.width), vh = Double(viewport.height)
        let cx = Double(canvas.minX), cy = Double(canvas.minY)
        let cw = Double(canvas.width), ch = Double(canvas.height)
        guard vx.isFinite, vy.isFinite, vw.isFinite, vh.isFinite,
              cx.isFinite, cy.isFinite, cw.isFinite, ch.isFinite,
              vw >= 0, vh >= 0, cw >= 0, ch >= 0 else { return false }
        let overlapX = max(min(cx + cw, vx + vw) - max(cx, vx), 0)
        let overlapY = max(min(cy + ch, vy + vh) - max(cy, vy), 0)
        let area = overlapX * overlapY
        if area <= 0 { return true }
        return area < min(48.0 * 48.0, max(cw * ch, 1.0) * 0.04)
    }
}
