import AppKit
import CCapturesSettings
import QuartzCore

/// Pure JSON transport to the shared update notice copy, fixtures and placement.
protocol UpdateNoticeTransport {
    func request(_ object: [String: Any]) throws -> [String: Any]
}

struct UpdateNoticeBridge: UpdateNoticeTransport {
    func request(_ object: [String: Any]) throws -> [String: Any] {
        let data = try JSONSerialization.data(withJSONObject: object)
        let pointer = String(decoding: data, as: UTF8.self).withCString { captures_update_notice_request_v1($0) }
        guard let pointer else { throw AppBridgeError.invalidResponse }
        defer { captures_settings_free_v1(pointer) }
        let responseData = Data(bytes: pointer, count: strlen(pointer))
        guard let response = try JSONSerialization.jsonObject(with: responseData) as? [String: Any],
              let ok = response["ok"] as? Bool else { throw AppBridgeError.invalidResponse }
        guard ok else { throw AppBridgeError.backend(response.string("error", "The update notice is unavailable.")) }
        guard let result = response["result"] as? [String: Any] else { throw AppBridgeError.invalidResponse }
        return result
    }
}

enum UpdateNoticeAction: Equatable {
    case dismiss, install, check, downloadVerify, cancelDownload, openDownloadPage
    case openPullRequest(String)
    /// The header's version link to its GitHub release; host-only, never sent by the presenter.
    case openRelease(String)

    init?(_ value: Any?) {
        guard let value = value as? [String: Any], let name = value["action"] as? String else { return nil }
        switch name {
        case "dismiss": self = .dismiss
        case "install": self = .install
        case "check": self = .check
        case "download_verify": self = .downloadVerify
        case "cancel_download": self = .cancelDownload
        case "open_download_page": self = .openDownloadPage
        case "open_pull_request":
            guard let url = value["url"] as? String else { return nil }
            self = .openPullRequest(url)
        default: return nil
        }
    }

    var name: String {
        switch self {
        case .dismiss: return "dismiss"
        case .install: return "install"
        case .check: return "check"
        case .downloadVerify: return "download_verify"
        case .cancelDownload: return "cancel_download"
        case .openDownloadPage: return "open_download_page"
        case .openPullRequest: return "open_pull_request"
        case .openRelease: return "open_release"
        }
    }
}

struct UpdateNoticeButton: Equatable {
    let label: String
    let enabled: Bool
    let action: UpdateNoticeAction
    /// A trailing shipping icon ("external-link" when it opens a web page).
    let trailingIcon: String?

    init?(_ value: Any?) {
        guard let value = value as? [String: Any], let label = value["label"] as? String,
              let action = UpdateNoticeAction(value["action"]) else { return nil }
        self.label = label
        enabled = value["enabled"] as? Bool ?? true
        self.action = action
        trailingIcon = value["trailing_icon"] as? String
    }
}

struct UpdateNoticeNoteItem: Equatable {
    /// A highlight's bold title; `text` is then its description.
    let title: String?
    let text: String
    let pullNumber: Int?
    let pullURL: String?
}

struct UpdateNoticeNoteGroup: Equatable {
    let displayVersion: String
    let items: [UpdateNoticeNoteItem]
    /// In one list of several releases, an older release's version, linked
    /// after each of its changes' titles.
    var tag: UpdateNoticeVersionLink? = nil
}

struct UpdateNoticeNotes: Equatable {
    let heading: String
    let stacked: Bool
    let intro: String?
    let empty: String?
    /// Follows `empty` inline: the release page when every highlight is for another OS.
    var emptyLink: UpdateNoticeVersionLink? = nil
    let groups: [UpdateNoticeNoteGroup]
}

struct UpdateNoticeDownload: Equatable {
    let label: String
    let detail: String
    let percent: Int?
    let percentLabel: String?
    let accessibleValue: String
}

struct UpdateNoticeError: Equatable {
    let message: String
    let fallbackPrefix: String
    let fallbackLink: String
    let fallbackSuffix: String
}

/// The shared presentation from `captures_app::update_notice::present`.
struct UpdateNoticePresentation: Equatable {
    let visualState: String
    let icon: String
    let iconTone: String
    let title: String
    let description: String
    let notes: UpdateNoticeNotes?
    let download: UpdateNoticeDownload?
    private(set) var restartMessage: String?
    private(set) var restartSeconds: Int
    let error: UpdateNoticeError?
    let statusMessage: String?
    /// The footer bar's muted line, with the restart icon, above its buttons.
    let footerNote: String?
    let dismiss: UpdateNoticeButton?
    let primary: UpdateNoticeButton?
    let hasFooter: Bool
    let dismissBlocked: Bool
    /// The version inside `description`, linked to its GitHub release.
    let versionLink: UpdateNoticeVersionLink?
    let cardWidth: CGFloat
    let cardHeight: CGFloat

    init(_ value: [String: Any]) throws {
        guard let visualState = value["visual_state"] as? String, let icon = value["icon"] as? String,
              let iconTone = value["icon_tone"] as? String, let title = value["title"] as? String,
              let description = value["description"] as? String,
              let cardWidth = value["card_width"] as? Double, let cardHeight = value["card_height"] as? Double
        else { throw AppBridgeError.invalidResponse }
        self.visualState = visualState; self.icon = icon; self.iconTone = iconTone
        self.title = title; self.description = description
        self.cardWidth = CGFloat(cardWidth); self.cardHeight = CGFloat(cardHeight)
        if let notes = value["notes"] as? [String: Any] {
            let groups = (notes["groups"] as? [[String: Any]] ?? []).map { group in
                UpdateNoticeNoteGroup(displayVersion: group.string("display_version"),
                    items: (group["items"] as? [[String: Any]] ?? []).map { item in
                        let pull = item["pull_request"] as? [String: Any]
                        return UpdateNoticeNoteItem(title: item["title"] as? String, text: item.string("text"),
                            pullNumber: pull?["number"] as? Int, pullURL: pull?["url"] as? String)
                    },
                    tag: (group["tag"] as? [String: Any]).flatMap { tag -> UpdateNoticeVersionLink? in
                        guard let text = tag["text"] as? String, let url = tag["url"] as? String else { return nil }
                        return UpdateNoticeVersionLink(text: text, url: url)
                    })
            }
            let emptyLink = (notes["empty_link"] as? [String: Any]).flatMap { link -> UpdateNoticeVersionLink? in
                guard let text = link["text"] as? String, let url = link["url"] as? String else { return nil }
                return UpdateNoticeVersionLink(text: text, url: url)
            }
            self.notes = UpdateNoticeNotes(heading: notes.string("heading"),
                stacked: notes.bool("stacked"), intro: notes["intro"] as? String,
                empty: notes["empty"] as? String, emptyLink: emptyLink, groups: groups)
        } else {
            notes = nil
        }
        if let download = value["download"] as? [String: Any] {
            self.download = UpdateNoticeDownload(label: download.string("label"), detail: download.string("detail"),
                percent: download["percent"] as? Int, percentLabel: download["percent_label"] as? String,
                accessibleValue: download.string("accessible_value"))
        } else {
            download = nil
        }
        let restart = value["restart"] as? [String: Any]
        restartMessage = restart?["message"] as? String
        restartSeconds = restart?["seconds_remaining"] as? Int ?? 0
        if let error = value["error"] as? [String: Any] {
            self.error = UpdateNoticeError(message: error.string("message"),
                fallbackPrefix: error.string("fallback_prefix"), fallbackLink: error.string("fallback_link"),
                fallbackSuffix: error.string("fallback_suffix"))
        } else {
            error = nil
        }
        statusMessage = value["status_message"] as? String
        footerNote = value["footer_note"] as? String
        let footer = value["footer"] as? [String: Any]
        hasFooter = footer != nil
        dismiss = UpdateNoticeButton(footer?["dismiss"])
        primary = UpdateNoticeButton(footer?["primary"])
        dismissBlocked = value["dismiss_blocked"] as? Bool ?? false
        if let link = value["version_link"] as? [String: Any], let text = link["text"] as? String,
           let url = link["url"] as? String, !text.isEmpty, description.contains(text) {
            versionLink = UpdateNoticeVersionLink(text: text, url: url)
        } else {
            versionLink = nil
        }
    }
}

extension UpdateNoticePresentation {
    /// A live restart's "Restarting in N…", which the host counts down itself
    /// (`update_notice::Restart::counting`), as on Windows and Linux.
    func counting(_ seconds: Int) -> UpdateNoticePresentation {
        var copy = self
        copy.restartMessage = "Restarting in \(seconds)…"
        copy.restartSeconds = seconds
        return copy
    }
}

struct UpdateNoticeVersionLink: Equatable {
    let text: String
    let url: String
}

/// Top-left logical desktop placement from `captures_app::tray_notice`.
struct UpdateNoticePlacement: Equatable {
    let frame: CGRect
    let caret: String
    let caretX: CGFloat
    let card: CGRect

    init(_ value: [String: Any]) throws {
        guard let placement = value["placement"] as? [String: Any], let card = value["card"] as? [String: Any]
        else { throw AppBridgeError.invalidResponse }
        func rect(_ value: [String: Any]) -> CGRect {
            CGRect(x: value["x"] as? Double ?? 0, y: value["y"] as? Double ?? 0,
                   width: value["width"] as? Double ?? 0, height: value["height"] as? Double ?? 0)
        }
        let frame = rect(placement)
        self.frame = frame
        caret = placement.string("caret", "none")
        caretX = CGFloat(placement["caret_x"] as? Double ?? Double(frame.width / 2))
        self.card = rect(card)
    }

    /// Converts a top-left desktop rectangle to an AppKit screen frame.
    static func cocoaFrame(_ rect: CGRect, primaryHeight: CGFloat) -> NSRect {
        NSRect(x: rect.minX, y: primaryHeight - rect.maxY, width: rect.width, height: rect.height)
    }

    static func topLeft(_ rect: NSRect, primaryHeight: CGFloat) -> CGRect {
        CGRect(x: rect.minX, y: primaryHeight - rect.maxY, width: rect.width, height: rect.height)
    }
}

/// Notice over either signed development checks or the isolated fixture source.
/// Only opt-in live acquisition downloads; neither source installs or relaunches.
final class UpdateNoticeModel {
    /// Matches `captures_app::update_notice::FIXTURES`.
    static let fixtures = ["available", "highlights", "long", "single", "closing", "manual", "downloading",
                           "restarting", "error", "checking", "up-to-date"]
    private let transport: UpdateNoticeTransport
    private var checkedPresentation: [String: Any]?
    private var checkGeneration = 0
    var checkAgain: () -> Void = {}
    var acquire: (UpdateNoticeAction) -> Void = { _ in }
    var openPullRequest: (String) -> Bool = { _ in false }
    private(set) var status: [String: Any]?
    private(set) var visible = false
    private(set) var simulating = false
    private(set) var tickInterval: TimeInterval?
    var showChangelog = true
    /// The stub's `ViewState` hold: the offered update's notes and height.
    private var held: [String: Any] = [:]
    var changed: () -> Void = {}
    var event: (String, [String: Any]) -> Void = { name, fields in
        var row = fields; row["event"] = name; Metrics.write(row)
    }

    init(transport: UpdateNoticeTransport = UpdateNoticeBridge()) { self.transport = transport }

    /// `raise: false` (Hide update pop-ups) keeps a new result off screen
    /// unless the notice is already open; `reveal` still shows it.
    func receiveCheck(_ presentation: [String: Any], generation: Int, raise: Bool = true) throws {
        _ = try UpdateNoticePresentation(presentation)
        checkedPresentation = presentation
        // Dismissing while checking also dismisses its eventual result. Only
        // a new explicit Check can reopen the notice.
        if generation != checkGeneration, raise { visible = true }
        checkGeneration = generation
        simulating = false; tickInterval = nil
        changed()
    }

    /// The menu bar's Update Available item shows the latest check again,
    /// even after it was dismissed (shipping `show_update_notice`).
    @discardableResult func reveal() -> Bool {
        guard checkedPresentation != nil else { return false }
        visible = true; changed(); return true
    }

    func load(fixture: String) throws {
        guard let status = try transport.request(["operation": "fixture", "name": fixture])["status"] as? [String: Any]
        else { throw AppBridgeError.invalidResponse }
        self.status = status
        held = [:]
        visible = true; simulating = false; tickInterval = nil
        changed()
    }

    func presentation() throws -> UpdateNoticePresentation {
        if let checkedPresentation { return try UpdateNoticePresentation(checkedPresentation) }
        return try UpdateNoticePresentation(present(status))
    }

    private func present(_ status: [String: Any]?) throws -> [String: Any] {
        var view: [String: Any] = ["show_changelog": showChangelog, "action_error": NSNull(), "installing": false]
        view.merge(held) { _, held in held }
        return try transport.request([
            "operation": "present", "status": status.map { $0 as Any } ?? NSNull(), "view": view,
        ])
    }

    func placement(monitor: CGRect, workArea: CGRect, tray: CGRect?, cardWidth: CGFloat,
                   cardHeight: CGFloat) throws -> UpdateNoticePlacement {
        func rect(_ value: CGRect) -> [String: Any] {
            ["x": value.minX, "y": value.minY, "width": value.width, "height": value.height]
        }
        return try UpdateNoticePlacement(transport.request([
            "operation": "placement", "monitor": rect(monitor), "work_area": rect(workArea),
            "tray": tray.map { rect($0) as Any } ?? NSNull(), "menu_bar_at_top": true,
            "card_width": cardWidth, "card_height": cardHeight,
        ]))
    }

    private func step(_ event: String) {
        guard let status else { return }
        do {
            let result = try transport.request(["operation": "stub", "status": status, "event": event])
            self.status = result["status"] as? [String: Any]
            // Shipping's `ViewState::follow`: the offered list and height stay
            // on screen while that update downloads and restarts.
            switch (status["state"] as? String, self.status?["state"] as? String) {
            case ("available"?, "downloading"?), ("available"?, "restarting"?):
                held = [:]
                let offered = try present(status)
                held = ["held_notes": offered["notes"] ?? NSNull(), "held_height": offered["card_height"] ?? 0]
            case (_, "downloading"?), (_, "restarting"?): break
            default: held = [:]
            }
            tickInterval = (result["tick_ms"] as? Double).map { $0 / 1000 }
            if self.status == nil {
                visible = false; simulating = false
                self.event("update-notice-restart-simulated", [:])
            }
        } catch {
            self.event("update-notice-error", ["error": error.localizedDescription])
        }
    }

    func perform(_ action: UpdateNoticeAction) {
        event("update-notice-action", ["action": action.name])
        switch action {
        case .dismiss:
            if (try? presentation().dismissBlocked) == true {
                event("update-notice-dismiss-blocked", [:]); return
            }
            visible = false; simulating = false; tickInterval = nil
            event("update-notice-dismissed", [:])
        case .install, .check:
            if checkedPresentation != nil {
                if action == .check { checkAgain() }
                else { acquire(action) }
                break
            }
            if action == .install, status?["state"] as? String == "available",
               status?["installable"] as? Bool == false {
                event("update-notice-open-url", ["kind": "release", "opened": false]); return
            }
            simulating = true
            step(action == .install ? "install" : "check")
        case .downloadVerify, .cancelDownload:
            if checkedPresentation != nil { acquire(action) }
        case .openPullRequest(let url):
            let opened = checkedPresentation != nil && openPullRequest(url)
            event("update-notice-open-url", ["kind": "pull_request", "url": url, "opened": opened])
        case .openDownloadPage:
            let url = "https://captur.es/#download"
            let opened = checkedPresentation != nil && openPullRequest(url)
            event("update-notice-open-url", ["kind": "download", "url": url, "opened": opened])
        case .openRelease(let url):
            let opened = checkedPresentation != nil && openPullRequest(url)
            event("update-notice-open-url", ["kind": "release", "url": url, "opened": opened])
        }
        changed()
    }

    func tick() {
        guard simulating, visible else { return }
        step("tick")
        changed()
    }
}

/// Shipping header glyphs and 14-point CSS-style spinner; no SF Symbol substitutes.
final class UpdateNoticeIconView: NSView {
    let iconName: String?
    private let ink: NSColor
    override var isFlipped: Bool { true }

    init(frame: NSRect, icon: String, tone: String, tokens: Tokens) {
        let fill: String, ink: String
        switch tone {
        case "accent": fill = "theme-accent"; ink = "theme-accent-ink"
        case "positive": fill = "positive"; ink = "positive-ink"
        case "signal": fill = "theme-signal"; ink = "theme-signal-ink"
        default: fill = "surface-sunken"; ink = "text"
        }
        self.ink = tokens.color(ink)
        switch icon {
        case "spinner": iconName = nil
        case "check": iconName = "check"
        case "warning": iconName = "warning"
        default: iconName = "capture"
        }
        super.init(frame: frame)
        wantsLayer = true
        layer?.backgroundColor = tokens.color(fill).cgColor
        layer?.cornerRadius = tokens.number("r-lg")
        if tone == "neutral" { layer?.borderWidth = 1; layer?.borderColor = tokens.color("border").cgColor }
        setAccessibilityElement(false)
        if icon == "spinner" {
            let spinner = CAShapeLayer()
            spinner.frame = NSRect(x: (frame.width - 14) / 2, y: (frame.height - 14) / 2, width: 14, height: 14)
            spinner.path = CGPath(ellipseIn: NSRect(x: 1, y: 1, width: 12, height: 12), transform: nil)
            spinner.fillColor = nil; spinner.strokeColor = self.ink.cgColor
            spinner.lineWidth = 2; spinner.strokeEnd = 0.75
            let rotation = CABasicAnimation(keyPath: "transform.rotation.z")
            rotation.fromValue = 0; rotation.toValue = 2 * Double.pi
            rotation.duration = 0.72; rotation.repeatCount = .infinity
            // Shipping's reduced-motion rule stops looping animations.
            if !NativeMotion.reduceMotion { spinner.add(rotation, forKey: "update-spin") }
            layer?.addSublayer(spinner)
        }
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    override func draw(_ dirtyRect: NSRect) {
        guard let iconName else { return }
        ink.setStroke(); ink.setFill()
        ShippingIcons.stroke(iconName,
            in: NSRect(x: (bounds.width - 18) / 2, y: (bounds.height - 18) / 2, width: 18, height: 18))
    }
}

/// Marks a version tag's range: the text colour and underlined on hover.
extension NSAttributedString.Key {
    static let updateNoticeHoverLink = NSAttributedString.Key("CapturesUpdateNoticeHoverLink")
}

/// Link-only text: clicks call the action instead of opening a browser.
/// The release notes' scroller: the list fades out at whichever edge has
/// more to read (Windows draws the same bands; GTK fades its undershoots),
/// under the token scroller.
final class UpdateNoticeNotesScroll: NSScrollView {
    let topFade = UpdateNoticeEdgeFade(top: true)
    let bottomFade = UpdateNoticeEdgeFade(top: false)
    var fadeColor: NSColor = .clear { didSet { [topFade, bottomFade].forEach { $0.color = fadeColor } } }
    /// `--s-6`, at most a quarter of the list's height.
    var fadeHeight: CGFloat = 16 { didSet { updateFades() } }

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        for fade in [topFade, bottomFade] { fade.isHidden = true; addSubview(fade) }
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    override func reflectScrolledClipView(_ clipView: NSClipView) {
        super.reflectScrolledClipView(clipView)
        updateFades()
    }

    override func tile() {
        super.tile()
        // Keep the fades above the list and below the scroller, which
        // AppKit (re)adds after them.
        if let scroller = verticalScroller, scroller.superview === self {
            for fade in [topFade, bottomFade] {
                guard let fadeIndex = subviews.firstIndex(of: fade),
                      let scrollerIndex = subviews.firstIndex(of: scroller),
                      fadeIndex > scrollerIndex else { continue }
                addSubview(fade, positioned: .below, relativeTo: scroller)
            }
        }
        updateFades()
    }

    /// How far the list is scrolled from its top, and how far it can go.
    var scrollOffsets: (offset: CGFloat, maximum: CGFloat) {
        guard let document = documentView else { return (0, 0) }
        let visible = contentView.bounds
        let maximum = max(0, document.frame.height - visible.height)
        let offset = contentView.isFlipped ? visible.minY : maximum - visible.minY
        return (min(max(0, offset), maximum), maximum)
    }

    func updateFades() {
        let (offset, maximum) = scrollOffsets
        let clip = contentView.frame
        let edge = min(fadeHeight, clip.height / 4)
        // An unflipped scroll view: the top edge is at maxY.
        let topY = isFlipped ? clip.minY : clip.maxY - edge
        let bottomY = isFlipped ? clip.maxY - edge : clip.minY
        topFade.frame = NSRect(x: clip.minX, y: topY, width: clip.width, height: edge)
        bottomFade.frame = NSRect(x: clip.minX, y: bottomY, width: clip.width, height: edge)
        topFade.isHidden = offset <= 0.5
        bottomFade.isHidden = maximum - offset <= 0.5
    }
}

/// One edge's fade: the surface behind the list at the outer edge, clear at
/// the inner one. It never takes clicks, so links under it still work.
final class UpdateNoticeEdgeFade: NSView {
    let top: Bool
    var color: NSColor = .clear { didSet { needsDisplay = true } }
    init(top: Bool) { self.top = top; super.init(frame: .zero) }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }
    override func draw(_ dirtyRect: NSRect) {
        guard let gradient = NSGradient(starting: color, ending: color.withAlphaComponent(0)) else { return }
        // Unflipped: the top edge is at maxY.
        let (outer, inner) = top ? (bounds.maxY, bounds.minY) : (bounds.minY, bounds.maxY)
        gradient.draw(from: NSPoint(x: 0, y: outer), to: NSPoint(x: 0, y: inner), options: [])
    }
}

final class UpdateNoticeLinkText: NSTextView, NSTextViewDelegate {
    var linkAction: (String) -> Void = { _ in }
    /// The version tags' hover colour; their resting colour is in the text.
    var hoverColor: NSColor = .labelColor
    private var hovered: (range: NSRange, color: Any?)?
    private var hoverTracking: NSTrackingArea?

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let hoverTracking { removeTrackingArea(hoverTracking) }
        let area = NSTrackingArea(rect: bounds, options: [.mouseMoved, .mouseEnteredAndExited, .activeAlways,
                                                          .inVisibleRect], owner: self, userInfo: nil)
        addTrackingArea(area); hoverTracking = area
    }

    override func mouseMoved(with event: NSEvent) {
        super.mouseMoved(with: event)
        setHover(at: convert(event.locationInWindow, from: nil))
    }

    override func mouseExited(with event: NSEvent) {
        super.mouseExited(with: event)
        setHover(at: nil)
    }

    private func setHover(at point: NSPoint?) {
        guard let storage = textStorage, let manager = layoutManager, let container = textContainer else { return }
        var range: NSRange?
        if let point, storage.length > 0 {
            let glyph = manager.glyphIndex(for: point, in: container)
            if glyph < manager.numberOfGlyphs {
                let box = manager.boundingRect(forGlyphRange: NSRange(location: glyph, length: 1), in: container)
                let index = manager.characterIndexForGlyph(at: glyph)
                var found = NSRange()
                if box.contains(point), index < storage.length,
                   storage.attribute(.updateNoticeHoverLink, at: index, effectiveRange: &found) != nil {
                    range = found
                }
            }
        }
        guard range != hovered?.range else { return }
        if let hovered {
            storage.removeAttribute(.underlineStyle, range: hovered.range)
            if let color = hovered.color { storage.addAttribute(.foregroundColor, value: color, range: hovered.range) }
        }
        hovered = range.map { range in
            let color = storage.attribute(.foregroundColor, at: range.location, effectiveRange: nil)
            storage.addAttribute(.foregroundColor, value: hoverColor, range: range)
            storage.addAttribute(.underlineStyle, value: NSUnderlineStyle.single.rawValue, range: range)
            return (range, color)
        }
    }
    // TextKit 1: the view does not own a storage it did not create.
    private var storage: NSTextStorage?

    init(frame: NSRect, text: NSAttributedString) {
        let storage = NSTextStorage(attributedString: text)
        let manager = NSLayoutManager()
        storage.addLayoutManager(manager)
        let container = NSTextContainer(containerSize: NSSize(width: frame.width, height: CGFloat.greatestFiniteMagnitude))
        container.lineFragmentPadding = 0
        container.widthTracksTextView = true
        manager.addTextContainer(container)
        self.storage = storage
        super.init(frame: frame, textContainer: container)
        isEditable = false; isSelectable = true; drawsBackground = false
        textContainerInset = .zero
        delegate = self
    }
    override init(frame: NSRect, textContainer: NSTextContainer?) { super.init(frame: frame, textContainer: textContainer) }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    func fittingHeight() -> CGFloat {
        guard let container = textContainer, let manager = layoutManager else { return 0 }
        manager.ensureLayout(for: container)
        return ceil(manager.usedRect(for: container).height)
    }

    func textView(_ textView: NSTextView, clickedOnLink link: Any, at charIndex: Int) -> Bool {
        linkAction((link as? URL)?.absoluteString ?? (link as? String) ?? "")
        return true
    }
}

/// The clickable, accessible link area over the version in the description;
/// the description label draws the text and restyles on `hoverChanged`.
final class UpdateNoticeLinkHotspot: NSView {
    var hoverChanged: (Bool) -> Void = { _ in }
    var press: () -> Void = {}
    private var tracking: NSTrackingArea?

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let tracking { removeTrackingArea(tracking) }
        let area = NSTrackingArea(rect: bounds, options: [.mouseEnteredAndExited, .activeAlways, .inVisibleRect],
                                  owner: self, userInfo: nil)
        addTrackingArea(area); tracking = area
    }
    // The notice panel is rarely key, so cursor rects alone never apply;
    // the always-active tracking area sets the cursor itself.
    override func mouseEntered(with event: NSEvent) { hoverChanged(true); NSCursor.pointingHand.set() }
    override func mouseExited(with event: NSEvent) { hoverChanged(false); NSCursor.arrow.set() }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
    // Claims the press so the matching mouseUp arrives here.
    override func mouseDown(with event: NSEvent) {}
    override func mouseUp(with event: NSEvent) {
        if bounds.contains(convert(event.locationInWindow, from: nil)) { press() }
    }
    override func resetCursorRects() { addCursorRect(bounds, cursor: .pointingHand) }
    override func isAccessibilityElement() -> Bool { true }
    override func accessibilityRole() -> NSAccessibility.Role? { .link }
    override func accessibilityPerformPress() -> Bool { press(); return true }
}

/// Solid `--surface-raised` card with a tray caret in a transparent window.
final class UpdateNoticeView: NSView {
    private let tokens: Tokens
    private var targets: [UpdateNoticeButtonTarget] = []
    var onAction: (UpdateNoticeAction) -> Void = { _ in }
    /// An update's card height for its rendered content: the header, the
    /// list at its natural height and the footer bar. Nil on other cards.
    private(set) var fittedHeight: CGFloat?
    /// The rendered card, and the restart bar's track where its dust starts.
    private(set) var card: NSView?
    private(set) var restartBar: NSView?
    /// When a live restart's bar runs empty; it drains smoothly toward it,
    /// as on Windows and Linux, instead of stepping once a second.
    var restartDeadline: Date?
    override var isFlipped: Bool { true }

    init(frame: NSRect, tokens: Tokens) {
        self.tokens = tokens
        super.init(frame: frame)
        wantsLayer = true
        layer?.backgroundColor = NSColor.clear.cgColor
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    private func label(_ text: String, size: String, color: String, weight: NSFont.Weight = .regular,
                       wraps: Bool = false) -> NSTextField {
        let field = wraps ? NSTextField(wrappingLabelWithString: text) : NSTextField(labelWithString: text)
        field.font = .capturesUI(ofSize: tokens.number(size), weight: weight)
        field.textColor = tokens.color(color)
        field.isSelectable = false
        return field
    }

    private func height(_ field: NSTextField, width: CGFloat) -> CGFloat {
        ceil(field.cell?.cellSize(forBounds: NSRect(x: 0, y: 0, width: width, height: 10_000)).height ?? 17)
    }

    private func sunkenBox(_ frame: NSRect, parent: NSView) -> Surface {
        let box = Surface(frame: frame)
        box.wantsLayer = true
        box.layer?.backgroundColor = tokens.color("surface-sunken").cgColor
        box.layer?.borderColor = tokens.color("border-subtle").cgColor
        box.layer?.borderWidth = 1
        box.layer?.cornerRadius = tokens.number("r-lg")
        parent.addSubview(box)
        return box
    }

    /// `drain`: seconds over which the fill empties from `fraction` to zero.
    @discardableResult
    private func bar(_ frame: NSRect, fraction: CGFloat?, drain: TimeInterval? = nil, parent: NSView) -> NSView {
        let track = NSView(frame: frame)
        track.wantsLayer = true
        track.layer?.backgroundColor = tokens.color("surface-canvas").cgColor
        track.layer?.cornerRadius = 2
        let fill = CALayer()
        fill.backgroundColor = tokens.color("info").cgColor
        fill.cornerRadius = 2
        let width = frame.width * min(max(fraction ?? 0.34, 0), 1)
        if drain != nil { fill.anchorPoint = .zero } // Shrink toward the left edge.
        fill.frame = CGRect(x: 0, y: 0, width: width, height: frame.height)
        if let drain, drain > 0 {
            let empty = CABasicAnimation(keyPath: "bounds.size.width")
            empty.fromValue = width; empty.toValue = 0
            empty.duration = drain; empty.timingFunction = CAMediaTimingFunction(name: .linear)
            fill.bounds.size.width = 0
            fill.add(empty, forKey: "update-restart-progress")
        }
        track.layer?.addSublayer(fill)
        if fraction == nil, !NativeMotion.reduceMotion {
            let slide = CABasicAnimation(keyPath: "position.x")
            slide.fromValue = -width / 2; slide.toValue = frame.width + width / 2
            slide.duration = 1.25; slide.repeatCount = .infinity
            fill.add(slide, forKey: "indeterminate")
        }
        parent.addSubview(track)
        return track
    }

    func render(_ p: UpdateNoticePresentation, placement: UpdateNoticePlacement) {
        subviews.forEach { $0.removeFromSuperview() }
        targets.removeAll()
        fittedHeight = nil
        restartBar = nil
        layer?.sublayers?.filter { $0.name == "update-caret" }.forEach { $0.removeFromSuperlayer() }
        let cardFrame = NSRect(x: placement.card.minX, y: placement.card.minY,
                               width: placement.card.width, height: placement.card.height)
        let card = Surface(frame: cardFrame)
        card.wantsLayer = true
        card.layer?.backgroundColor = tokens.color("surface-raised").cgColor
        card.layer?.borderColor = tokens.color("border").cgColor
        card.layer?.borderWidth = 1
        card.layer?.cornerRadius = tokens.number("r-xl")
        card.layer?.shadowColor = NSColor.black.cgColor
        card.layer?.shadowOpacity = 0.35
        card.layer?.shadowRadius = 10
        card.layer?.shadowOffset = NSSize(width: 0, height: -8)
        card.setAccessibilityRole(.group)
        card.setAccessibilityLabel(p.title)
        card.setAccessibilityHelp(p.description)
        addSubview(card)
        self.card = card

        // CSS-style triangle caret (not a rotated square) toward the tray icon.
        if placement.caret != "none" {
            let caret = CAShapeLayer()
            caret.name = "update-caret"
            let path = CGMutablePath()
            let half: CGFloat = 7, size: CGFloat = 8, x = placement.caretX
            if placement.caret == "top" {
                path.move(to: CGPoint(x: x, y: 0))
                path.addLine(to: CGPoint(x: x + half, y: size))
                path.addLine(to: CGPoint(x: x - half, y: size))
            } else {
                let bottom = bounds.height
                path.move(to: CGPoint(x: x - half, y: bottom - size))
                path.addLine(to: CGPoint(x: x + half, y: bottom - size))
                path.addLine(to: CGPoint(x: x, y: bottom))
            }
            path.closeSubpath()
            caret.path = path
            caret.fillColor = tokens.color("surface-raised").cgColor
            caret.zPosition = 10
            layer?.addSublayer(caret)
        }

        let s3 = tokens.number("s-3"), s4 = tokens.number("s-4")
        let s5 = tokens.number("s-5"), s6 = tokens.number("s-6")
        let width = cardFrame.width, heightTotal = cardFrame.height
        // An update's own cards: no icon, one list under a hairline, and a
        // darker footer bar holding the restart note, progress and buttons.
        let update = p.icon == "none"
        // Header.
        if !update {
            card.addSubview(UpdateNoticeIconView(frame: NSRect(x: s6, y: s6, width: 36, height: 36),
                icon: p.icon, tone: p.iconTone, tokens: tokens))
        }
        let copyX = update ? s6 : s6 + 36 + s4, copyWidth = width - copyX - s6
        let title = label(p.title, size: "text-lg", color: "text", weight: .semibold)
        title.frame = NSRect(x: copyX, y: s6 - 2, width: copyWidth, height: 20)
        title.lineBreakMode = .byTruncatingTail
        card.addSubview(title)
        let description = label(p.description, size: "text-sm", color: "text-subtle")
        description.frame = NSRect(x: copyX, y: s6 + 20, width: copyWidth, height: 17)
        description.lineBreakMode = .byTruncatingTail
        card.addSubview(description)
        if let link = p.versionLink, let range = p.description.range(of: link.text) {
            // A plain external link like Caper's: muted with its external-link
            // icon (12 pt, 4 pt after the text; on an update's card 10 pt, 2 pt
            // after it and raised to its top right) at rest, the text colour
            // and underlined on hover.
            let truncating = NSMutableParagraphStyle()
            truncating.lineBreakMode = .byTruncatingTail
            let plain: [NSAttributedString.Key: Any] = [
                .font: NSFont.capturesUI(ofSize: tokens.number("text-sm")),
                .foregroundColor: tokens.color("text-subtle"), .paragraphStyle: truncating,
            ]
            let prefix = String(p.description[..<range.lowerBound])
            let suffix = String(p.description[range.upperBound...])
            let linkText = link.text
            let font = NSFont.capturesUI(ofSize: tokens.number("text-sm"))
            let (gap, side): (CGFloat, CGFloat) = update ? (2, 10) : (4, 12)
            let icon: (NSColor) -> NSAttributedString = { color in
                UpdateNoticeView.linkIcon(color: color, gap: gap, side: side, font: font, raised: update)
            }
            let styled: (Bool) -> NSAttributedString = { [tokens] hovered in
                var linked = plain
                if hovered {
                    linked[.foregroundColor] = tokens.color("text")
                    linked[.underlineStyle] = NSUnderlineStyle.single.rawValue
                }
                let text = NSMutableAttributedString(string: prefix, attributes: plain)
                text.append(NSAttributedString(string: linkText, attributes: linked))
                text.append(icon(tokens.color(hovered ? "text" : "text-subtle")))
                text.append(NSAttributedString(string: suffix, attributes: plain))
                return text
            }
            description.attributedStringValue = styled(false)
            // NSTextField labels draw their text 2 pt in.
            let linkX = 2 + ceil(NSAttributedString(string: prefix, attributes: plain).size().width)
            let linkWidth = ceil(NSAttributedString(string: linkText, attributes: plain).size().width) + gap + side
            let hotspot = UpdateNoticeLinkHotspot(frame: NSRect(x: description.frame.minX + linkX,
                y: description.frame.minY, width: max(0, min(linkWidth, description.frame.width - linkX)),
                height: description.frame.height))
            hotspot.setAccessibilityLabel(link.text)
            hotspot.setAccessibilityHelp("Opens this release on GitHub")
            hotspot.toolTip = "View this release on GitHub"
            hotspot.hoverChanged = { [weak description, tokens] hovered in
                guard let description else { return }
                if !NativeMotion.reduceMotion {
                    description.wantsLayer = true
                    let fade = CATransition()
                    fade.type = .fade
                    fade.duration = Double(tokens.number("dur-3")) / 1000
                    fade.timingFunction = CAMediaTimingFunction(name: .easeInEaseOut)
                    description.layer?.add(fade, forKey: "hover")
                }
                description.attributedStringValue = styled(hovered)
            }
            hotspot.press = { [weak self] in self?.onAction(.openRelease(link.url)) }
            card.addSubview(hotspot)
        }
        let headerBottom = update ? s6 + 20 + 17 + s5 : s6 + 36 + s5 + 3

        // Footer anchored to the bottom: on an update's card, a sunken bar
        // with the note and any progress above the buttons.
        let hMd = tokens.number("h-md")
        let bodyWidth = width - s6 * 2
        var barTop = heightTotal
        var progressY: CGFloat = 0
        var noteField: NSTextField?
        if update {
            var barHeight = s5 + s6
            if let note = p.footerNote {
                let field = label(note, size: "text-sm", color: "text-faint", wraps: true)
                field.frame.size = NSSize(width: bodyWidth - 12 - s3, height: height(field, width: bodyWidth - 12 - s3))
                noteField = field
                barHeight += field.frame.height + s4
            }
            if p.hasFooter { barHeight += hMd }
            if p.download != nil { barHeight += 17 + s4 + 4 }
            if p.restartMessage != nil { barHeight += 17 + s4 + 4 }
            barTop = heightTotal - barHeight
            // The bar's fill keeps the card's bottom corners: a rounded box
            // clipped to the bar, its top corners above the clip.
            let radius = tokens.number("r-xl") - 1
            let clip = Surface(frame: NSRect(x: 1, y: barTop, width: width - 2, height: barHeight - 1))
            clip.wantsLayer = true
            clip.layer?.masksToBounds = true
            let fill = NSView(frame: NSRect(x: 0, y: -radius, width: clip.frame.width, height: clip.frame.height + radius))
            fill.wantsLayer = true
            fill.layer?.backgroundColor = tokens.color("surface-sunken").cgColor
            fill.layer?.cornerRadius = radius
            clip.addSubview(fill)
            let rule = NSView(frame: NSRect(x: 0, y: 0, width: clip.frame.width, height: 1))
            rule.wantsLayer = true
            rule.layer?.backgroundColor = tokens.color("border-subtle").cgColor
            clip.addSubview(rule)
            card.addSubview(clip)
            var y = barTop + s5
            if let field = noteField, let note = p.footerNote {
                let glyph = NSImageView(frame: NSRect(x: s6, y: y + 2, width: 12, height: 12))
                glyph.image = NSImage(size: glyph.frame.size, flipped: true) { [tokens] rect in
                    tokens.color("text-faint").setStroke()
                    ShippingIcons.stroke("restart", in: rect, width: 2)
                    return true
                }
                glyph.setAccessibilityElement(false)
                card.addSubview(glyph)
                field.frame.origin = NSPoint(x: s6 + 12 + s3, y: y)
                field.setAccessibilityLabel(note)
                card.addSubview(field)
                y += field.frame.height + s4
            }
            progressY = y
        }
        let footerTop = update ? heightTotal - s6 - hMd - s4
            : p.hasFooter ? heightTotal - (s4 + hMd + s6) : heightTotal - s4
        if p.hasFooter {
            let y = footerTop + s4
            if let dismiss = p.dismiss {
                let size = (dismiss.label as NSString).size(withAttributes: [.font: NSFont.capturesUI(ofSize: tokens.number("text-md"), weight: .medium)])
                let button = CaptureButton(dismiss.label, frame: NSRect(x: s6, y: y, width: max(72, ceil(size.width) + 32), height: hMd), tokens: tokens) { [weak self] in self?.onAction(dismiss.action) }
                button.isEnabled = dismiss.enabled
                card.addSubview(button)
            }
            if let primary = p.primary {
                let size = (primary.label as NSString).size(withAttributes: [.font: NSFont.capturesUI(ofSize: tokens.number("text-md"), weight: .medium)])
                let iconWidth = primary.trailingIcon == nil ? 0 : CaptureButton.trailingIconWidth
                let buttonWidth = max(104, ceil(size.width) + 32 + iconWidth)
                let button = CaptureButton(primary.label, frame: NSRect(x: width - s6 - buttonWidth, y: y, width: buttonWidth, height: hMd), tokens: tokens) { [weak self] in self?.onAction(primary.action) }
                button.trailingIcon = primary.trailingIcon
                button.primary = true
                button.isEnabled = primary.enabled
                button.keyEquivalent = "\r"
                card.addSubview(button)
            }
        }
        let bodyBottom = update ? barTop : footerTop - s4

        // Body.
        var y = headerBottom
        var listHeight: CGFloat = 0
        if let notes = p.notes {
            let box: NSView
            var innerY: CGFloat, innerX: CGFloat
            if update {
                // One list under a hairline, straight on the card.
                box = Surface(frame: NSRect(x: s6, y: y, width: bodyWidth, height: max(40, bodyBottom - y)))
                let rule = NSView(frame: NSRect(x: 0, y: 0, width: bodyWidth, height: 1))
                rule.wantsLayer = true
                rule.layer?.backgroundColor = tokens.color("border-subtle").cgColor
                box.addSubview(rule)
                card.addSubview(box)
                innerY = 1 + s5; innerX = 0
            } else {
                box = sunkenBox(NSRect(x: s6, y: y, width: bodyWidth, height: max(40, bodyBottom - y)), parent: card)
                let heading = label(notes.heading.uppercased(), size: "text-2xs", color: "text-subtle", weight: .semibold)
                heading.frame = NSRect(x: s5, y: s5, width: 160, height: 16)
                box.addSubview(heading)
                innerY = s5 + 16 + s4; innerX = s5
            }
            let innerWidth = box.frame.width - innerX * 2
            if let intro = notes.intro {
                let field = label(intro, size: "text-sm", color: "text-subtle", wraps: true)
                let h = height(field, width: innerWidth)
                field.frame = NSRect(x: innerX, y: innerY, width: innerWidth, height: h)
                box.addSubview(field)
                innerY += h + s4
            }
            let text = NSMutableAttributedString()
            let paragraph = NSMutableParagraphStyle()
            paragraph.headIndent = s5; paragraph.firstLineHeadIndent = 0
            paragraph.paragraphSpacing = s3
            paragraph.tabStops = [NSTextTab(textAlignment: .left, location: s5, options: [:])]
            let groupStyle = NSMutableParagraphStyle()
            groupStyle.paragraphSpacing = s3; groupStyle.paragraphSpacingBefore = s4
            let body: [NSAttributedString.Key: Any] = [
                .font: NSFont.capturesUI(ofSize: tokens.number("text-sm")),
                .foregroundColor: tokens.color("text-muted"), .paragraphStyle: paragraph,
            ]
            // Highlights: a bullet and bold title, s-1 over the description
            // (kept at the bullet indent), then s-4 before the next item.
            let titleStyle = NSMutableParagraphStyle()
            titleStyle.headIndent = s5; titleStyle.firstLineHeadIndent = 0
            titleStyle.paragraphSpacing = tokens.number("s-1")
            titleStyle.tabStops = paragraph.tabStops
            let highlightStyle = NSMutableParagraphStyle()
            highlightStyle.headIndent = s5; highlightStyle.firstLineHeadIndent = s5
            highlightStyle.paragraphSpacing = s4
            var highlightBody = body
            highlightBody[.paragraphStyle] = highlightStyle
            let highlightTitle: [NSAttributedString.Key: Any] = [
                .font: NSFont.capturesUI(ofSize: tokens.number("text-sm"), weight: .semibold),
                .foregroundColor: tokens.color("text"), .paragraphStyle: titleStyle,
            ]
            if let empty = notes.empty {
                let plain: [NSAttributedString.Key: Any] = [
                    .font: NSFont.capturesUI(ofSize: tokens.number("text-sm")),
                    .foregroundColor: tokens.color("text-subtle"),
                ]
                text.append(NSAttributedString(string: empty, attributes: plain))
                if let emptyLink = notes.emptyLink {
                    var link = plain
                    link[.link] = emptyLink.url
                    link[.cursor] = NSCursor.pointingHand
                    link[.foregroundColor] = tokens.color("text")
                    link[.underlineStyle] = NSUnderlineStyle.single.rawValue
                    text.append(NSAttributedString(string: " ", attributes: plain))
                    text.append(NSAttributedString(string: emptyLink.text, attributes: link))
                }
            }
            // An older release's version, linked after a change's title (or
            // text): small and faint, the text colour and underlined on hover.
            let tag: (UpdateNoticeVersionLink) -> NSAttributedString = { [tokens] tag in
                let font = NSFont.capturesUI(ofSize: tokens.number("text-xs"))
                let text = NSMutableAttributedString(string: " ")
                text.append(NSAttributedString(string: tag.text, attributes: [
                    .font: font, .foregroundColor: tokens.color("text-faint"), .link: tag.url,
                    .updateNoticeHoverLink: true, .toolTip: "View this release on GitHub",
                ]))
                text.append(UpdateNoticeView.linkIcon(color: tokens.color("text-faint"), gap: 2, side: 9,
                                                      font: font, raised: true))
                return text
            }
            for (index, group) in notes.groups.enumerated() {
                if notes.stacked && !update {
                    let style: NSParagraphStyle = index == 0 ? NSParagraphStyle.default : groupStyle
                    text.append(NSAttributedString(string: (text.length > 0 ? "\n" : "") + group.displayVersion + "\n", attributes: [
                        .font: NSFont.capturesMonoDigits(ofSize: tokens.number("text-sm"), weight: .semibold),
                        .foregroundColor: tokens.color("text"), .paragraphStyle: style,
                    ]))
                }
                for item in group.items {
                    if text.length > 0, !text.string.hasSuffix("\n") { text.append(NSAttributedString(string: "\n", attributes: body)) }
                    var bullet = body
                    bullet[.foregroundColor] = tokens.color("text-faint")
                    let itemBody: [NSAttributedString.Key: Any]
                    if let title = item.title {
                        bullet[.paragraphStyle] = titleStyle
                        text.append(NSAttributedString(string: "•\t", attributes: bullet))
                        text.append(NSAttributedString(string: title, attributes: highlightTitle))
                        if let version = group.tag { text.append(tag(version)) }
                        text.append(NSAttributedString(string: "\n", attributes: highlightTitle))
                        itemBody = highlightBody
                    } else {
                        text.append(NSAttributedString(string: "•\t", attributes: bullet))
                        itemBody = body
                    }
                    text.append(NSAttributedString(string: item.text, attributes: itemBody))
                    if let number = item.pullNumber, let url = item.pullURL {
                        var link = itemBody
                        link[.link] = url
                        link[.foregroundColor] = tokens.color("text")
                        link[.underlineStyle] = NSUnderlineStyle.single.rawValue
                        text.append(NSAttributedString(string: " ", attributes: itemBody))
                        text.append(NSAttributedString(string: "#\(number)", attributes: link))
                    }
                    if item.title == nil, let version = group.tag { text.append(tag(version)) }
                }
            }
            let scroll = UpdateNoticeNotesScroll(frame: NSRect(x: innerX, y: innerY, width: innerWidth,
                height: max(20, box.frame.height - innerY - s5)))
            // Long notes fade out at whichever edge has more to read, into
            // the card or the sunken box behind them, as on Windows and GTK.
            scroll.fadeColor = tokens.color(update ? "surface-raised" : "surface-sunken")
            scroll.fadeHeight = s6
            scroll.drawsBackground = false; scroll.hasVerticalScroller = true; scroll.autohidesScrollers = true
            scroll.useTokenScrollers(tokens)
            scroll.borderType = .noBorder
            let list = UpdateNoticeLinkText(frame: NSRect(x: 0, y: 0, width: innerWidth - 4, height: 10), text: text)
            // Links carry their own colours; tags change on hover.
            list.linkTextAttributes = [.cursor: NSCursor.pointingHand]
            list.hoverColor = tokens.color("text")
            listHeight = innerY + list.fittingHeight() + s5
            list.frame.size.height = max(list.fittingHeight(), scroll.frame.height)
            list.setAccessibilityLabel(notes.heading)
            let releaseURLs = Set([notes.emptyLink?.url].compactMap { $0 } + notes.groups.compactMap { $0.tag?.url })
            list.linkAction = { [weak self] url in
                self?.onAction(releaseURLs.contains(url) ? .openRelease(url) : .openPullRequest(url))
            }
            scroll.documentView = list
            box.addSubview(scroll)
        }
        if update { fittedHeight = headerBottom + listHeight + (heightTotal - barTop) }
        // On an update's card, progress sits in the footer bar under its note.
        let progressBox = { [self] (y: CGFloat) -> NSView in
            if update {
                let box = Surface(frame: NSRect(x: s6 - s5, y: y - s5, width: bodyWidth + s5 * 2,
                                               height: s5 * 2 + 17 + s4 + 4))
                card.addSubview(box)
                return box
            }
            return self.sunkenBox(NSRect(x: s6, y: y, width: bodyWidth, height: s5 * 2 + 17 + s4 + 4), parent: card)
        }
        if update { y = progressY }
        if let download = p.download {
            let box = progressBox(y)
            let title = label(download.label, size: "text-sm", color: "text-subtle")
            title.sizeToFit()
            title.frame.origin = NSPoint(x: s5, y: s5)
            box.addSubview(title)
            let detail = label(download.detail, size: "text-sm", color: "text-faint")
            detail.frame = NSRect(x: title.frame.maxX + s2(), y: s5, width: 180, height: 17)
            box.addSubview(detail)
            if let percent = download.percentLabel {
                let value = label(percent, size: "text-sm", color: "text", weight: .semibold)
                value.alignment = .right
                value.frame = NSRect(x: box.frame.width - s5 - 60, y: s5, width: 60, height: 17)
                box.addSubview(value)
            }
            bar(NSRect(x: s5, y: s5 + 17 + s4, width: box.frame.width - s5 * 2, height: 4),
                fraction: download.percent.map { CGFloat($0) / 100 }, parent: box)
            box.setAccessibilityElement(true); box.setAccessibilityRole(.progressIndicator)
            box.setAccessibilityLabel("Downloading update"); box.setAccessibilityValue(download.accessibleValue)
            y = box.frame.maxY + (update ? -s5 : s3)
        }
        if let message = p.restartMessage {
            let box = progressBox(y)
            let text = label(message, size: "text-sm", color: "text-subtle")
            text.frame = NSRect(x: s5, y: s5, width: box.frame.width - s5 * 2, height: 17)
            box.addSubview(text)
            // `update-restart-progress`: full, emptying over the countdown.
            // Reduced motion keeps the once-a-second steps.
            var fraction = CGFloat(p.restartSeconds) / 3
            var drain: TimeInterval?
            if let deadline = restartDeadline, !NativeMotion.reduceMotion {
                let left = max(0, deadline.timeIntervalSinceNow)
                fraction = CGFloat(left / 3); drain = left
            }
            restartBar = bar(NSRect(x: s5, y: s5 + 17 + s4, width: box.frame.width - s5 * 2, height: 4),
                fraction: fraction, drain: drain, parent: box)
            box.setAccessibilityElement(true); box.setAccessibilityRole(.staticText); box.setAccessibilityLabel(message)
            y = box.frame.maxY + (update ? -s5 : s3)
        }
        if update { y = headerBottom }
        if let error = p.error {
            let message = label(error.message, size: "text-sm", color: "danger-text", wraps: true)
            let messageHeight = height(message, width: bodyWidth - s5 * 2)
            let box = Surface(frame: NSRect(x: s6, y: y, width: bodyWidth, height: messageHeight + s5 * 2))
            box.wantsLayer = true
            box.layer?.backgroundColor = tokens.color("danger-surface").cgColor
            box.layer?.borderColor = tokens.color("danger-border").cgColor
            box.layer?.borderWidth = 1
            box.layer?.cornerRadius = tokens.number("r-lg")
            message.frame = NSRect(x: s5, y: s5, width: bodyWidth - s5 * 2, height: messageHeight)
            message.setAccessibilityRole(.staticText)
            box.addSubview(message)
            card.addSubview(box)
            let plain: [NSAttributedString.Key: Any] = [
                .font: NSFont.capturesUI(ofSize: tokens.number("text-sm")), .foregroundColor: tokens.color("text-subtle"),
            ]
            var link = plain
            link[.link] = "https://captur.es/#download"
            link[.foregroundColor] = tokens.color("text")
            link[.underlineStyle] = NSUnderlineStyle.single.rawValue
            let fallback = NSMutableAttributedString(string: error.fallbackPrefix, attributes: plain)
            fallback.append(NSAttributedString(string: error.fallbackLink, attributes: link))
            fallback.append(NSAttributedString(string: error.fallbackSuffix, attributes: plain))
            let text = UpdateNoticeLinkText(frame: NSRect(x: s6, y: box.frame.maxY + s3, width: bodyWidth, height: 18), text: fallback)
            text.linkTextAttributes = [.foregroundColor: tokens.color("text"), .underlineStyle: NSUnderlineStyle.single.rawValue,
                                       .cursor: NSCursor.pointingHand]
            text.linkAction = { [weak self] _ in self?.onAction(.openDownloadPage) }
            card.addSubview(text)
            y = text.frame.maxY + s3
        }
        if let message = p.statusMessage {
            let text = label(message, size: "text-sm", color: "text-subtle", wraps: true)
            text.frame = NSRect(x: s6, y: y, width: bodyWidth, height: height(text, width: bodyWidth))
            text.setAccessibilityRole(.staticText)
            card.addSubview(text)
        }
    }

    private func s2() -> CGFloat { tokens.number("s-2") }

    /// Caper's external-link icon after a link: `gap` then a `side`-point
    /// glyph, centred on the cap height or raised to the text's top right.
    static func linkIcon(color: NSColor, gap: CGFloat, side: CGFloat, font: NSFont, raised: Bool) -> NSAttributedString {
        let attachment = NSTextAttachment()
        attachment.image = NSImage(size: NSSize(width: gap + side, height: side), flipped: true) { _ in
            color.setStroke()
            ShippingIcons.stroke("release-link", in: NSRect(x: gap, y: 0, width: side, height: side), width: 2)
            return true
        }
        // Raised: the top clears the cap height, as GTK and Win32 sit it at the line's top.
        let y = raised ? font.capHeight - side * 0.6 : (font.capHeight - side) / 2
        attachment.bounds = NSRect(x: 0, y: y, width: gap + side, height: side)
        return NSAttributedString(attachment: attachment)
    }
}

/// Retained closure target for AppKit buttons that are not CaptureButtons.
final class UpdateNoticeButtonTarget: NSObject {
    let block: () -> Void
    init(_ block: @escaping () -> Void) { self.block = block }
    @objc func fire() { block() }
}

final class UpdateNoticePanel: NSPanel {
    var escape: () -> Void = {}
    override var canBecomeKey: Bool { true }
    override func cancelOperation(_ sender: Any?) { escape() }
    override func keyDown(with event: NSEvent) {
        if event.keyCode == 53 { escape() } else { super.keyDown(with: event) }
    }
}

/// Presents signed check notices or the separate workbench fixture.
final class UpdateNoticeController {
    let model: UpdateNoticeModel
    private var tokens: Tokens
    private let tray: String
    var statusItemFrame: (() -> NSRect?)?
    private var panel: UpdateNoticePanel?
    private var view: UpdateNoticeView?
    /// The rendered card, for workbench screenshots.
    var contentView: NSView? { view }
    private var timer: Timer?
    private var suspended = false
    private var lastReport: [String: Any] = [:]
    /// When the restart dust (from 3 s into the restart state) has gone, and
    /// Captures may quit; the stub "restart" keeps the panel until then.
    private(set) var restartExitEnd: Date?
    /// Starts the dust as the countdown ends.
    private var dustTimer: Timer?
    /// The card's dust over the grown panel while it plays.
    private(set) var dustOverlay: PreviewMotionOverlay?
    /// Workbench `--dust-at`: the dust held this many seconds in.
    var dustAt: Double?
    /// When a live restart's countdown began; the checks report it once.
    private var restartStarted: Date?
    /// The offered card's fitted height, held while its list downloads and restarts.
    private var heldHeight: CGFloat = 0

    init(tokens: Tokens, tray: String = "top", model: UpdateNoticeModel = UpdateNoticeModel()) {
        self.tokens = tokens; self.tray = tray; self.model = model
        model.changed = { [weak self] in self?.render() }
    }

    func present(fixture: String) {
        do { try model.load(fixture: fixture) } catch {
            Metrics.write(["event": "update-notice-error", "error": error.localizedDescription])
        }
    }

    func close() {
        timer?.invalidate(); timer = nil; panel?.close(); panel = nil; view = nil
        dustTimer?.invalidate(); dustTimer = nil; dustOverlay = nil
        restartExitEnd = nil; restartStarted = nil
    }
    func refresh() { render() }
    func setSuspended(_ suspended: Bool) { self.suspended = suspended; render() }
    func restyle(_ tokens: Tokens) { close(); self.tokens = tokens; render() }

    /// A one-shot timer in the common modes. Quitting to install returns
    /// `.terminateLater`, which runs the main loop in the modal panel mode
    /// until AppKit gets its reply: a default-mode timer would never fire, and
    /// the restart countdown would stay on 3.
    private static func schedule(after interval: TimeInterval, _ fire: @escaping () -> Void) -> Timer {
        let timer = Timer(timeInterval: interval, repeats: false) { _ in fire() }
        RunLoop.main.add(timer, forMode: .common)
        return timer
    }

    private func render() {
        timer?.invalidate(); timer = nil
        guard !suspended else { close(); return }
        if !model.visible, let end = restartExitEnd, end.timeIntervalSinceNow > 0, let panel {
            // The stub restart finished: let the exit fade end, accepting no input.
            panel.ignoresMouseEvents = true
            timer = Self.schedule(after: end.timeIntervalSinceNow) { [weak self] in self?.close() }
            return
        }
        guard model.visible, let screen = NSScreen.main ?? NSScreen.screens.first,
              let primaryHeight = NSScreen.screens.first?.frame.maxY else { close(); return }
        do {
            var presentation = try model.presentation()
            // The card is dust now; a failed restart brings it back.
            if dustOverlay != nil {
                if presentation.visualState == "restarting" { return }
                endDust()
            }
            // A live restart counts 3, 2, 1 here; the stub ticks its own status.
            var countdownTick: TimeInterval?
            var restartDeadline: Date?
            if presentation.visualState == "restarting", dustAt != nil {
                // `--dust-at`: the card as the countdown leaves it.
                presentation = presentation.counting(1)
            } else if presentation.visualState == "restarting", !model.simulating {
                let started = restartStarted ?? Date()
                restartStarted = started
                let elapsed = floor(max(0, Date().timeIntervalSince(started)))
                restartDeadline = started.addingTimeInterval(TimeInterval(presentation.restartSeconds))
                let seconds = max(1, presentation.restartSeconds - Int(elapsed))
                presentation = presentation.counting(seconds)
                if seconds > 1 { countdownTick = started.addingTimeInterval(elapsed + 1).timeIntervalSinceNow }
            } else {
                restartStarted = nil
            }
            let monitor = UpdateNoticePlacement.topLeft(screen.frame, primaryHeight: primaryHeight)
            let workArea = UpdateNoticePlacement.topLeft(screen.visibleFrame, primaryHeight: primaryHeight)
            let trayRect: CGRect?
            if let actual = statusItemFrame?() {
                trayRect = UpdateNoticePlacement.topLeft(actual, primaryHeight: primaryHeight)
            } else {
                switch tray {
                case "none": trayRect = nil
                case "bottom": trayRect = CGRect(x: monitor.maxX - 180, y: monitor.maxY - 36, width: 24, height: 36)
                default: trayRect = CGRect(x: monitor.maxX - 180, y: monitor.minY, width: 24, height: 24)
                }
            }
            var placement = try model.placement(monitor: monitor, workArea: workArea, tray: trayRect,
                cardWidth: presentation.cardWidth, cardHeight: presentation.cardHeight)
            let frame = UpdateNoticePlacement.cocoaFrame(placement.frame, primaryHeight: primaryHeight)
            let created = panel == nil
            if panel == nil {
                let panel = UpdateNoticePanel(contentRect: frame, styleMask: [.borderless, .nonactivatingPanel],
                    backing: .buffered, defer: false)
                panel.title = "Captures Update"; panel.isReleasedWhenClosed = false
                panel.isOpaque = false; panel.backgroundColor = .clear; panel.hasShadow = false
                panel.level = .floating; panel.hidesOnDeactivate = false
                panel.becomesKeyOnlyIfNeeded = true
                panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
                panel.escape = { [weak self] in self?.model.perform(.dismiss) }
                let view = UpdateNoticeView(frame: NSRect(origin: .zero, size: frame.size), tokens: tokens)
                view.onAction = { [weak self] action in self?.model.perform(action) }
                panel.contentView = view
                self.panel = panel; self.view = view
            }
            panel?.setFrame(frame, display: false)
            view?.frame = NSRect(origin: .zero, size: frame.size)
            view?.restartDeadline = restartDeadline
            view?.render(presentation, placement: placement)
            // The shared height estimates each change's rows; an update's card
            // shrinks to its rendered list, and holds the offered card's
            // height while that list stays on to download and restart.
            if let fitted = view?.fittedHeight {
                // Whole points, so the caret tip stays put across heights.
                var height = min(ceil(fitted), presentation.cardHeight)
                switch presentation.visualState {
                case "available": heldHeight = height
                case "downloading", "restarting":
                    if presentation.notes != nil { height = min(max(height, heldHeight), presentation.cardHeight) }
                default: heldHeight = 0
                }
                if abs(height - placement.card.height) > 0.5 {
                    placement = try model.placement(monitor: monitor, workArea: workArea, tray: trayRect,
                        cardWidth: presentation.cardWidth, cardHeight: height)
                    let frame = UpdateNoticePlacement.cocoaFrame(placement.frame, primaryHeight: primaryHeight)
                    panel?.setFrame(frame, display: false)
                    view?.frame = NSRect(origin: .zero, size: frame.size)
                    view?.render(presentation, placement: placement)
                }
            } else {
                heldHeight = 0
            }
            panel?.orderFrontRegardless()
            panel?.ignoresMouseEvents = false
            if let view {
                if created {
                    // Shipping `.update-notice`: ui-pop-in over --dur-4.
                    NativeMotion.play("update_notice_in", on: view, tokens: tokens)
                }
                if presentation.visualState == "restarting" {
                    if restartExitEnd == nil {
                        // As the countdown ends the card crumbles into the
                        // mini previews' Delete dust; Captures quits after.
                        let timing = Self.restartTiming(reduced: NativeMotion.reduceMotion)
                        let delay = dustAt == nil ? timing.delay : 0.6
                        restartExitEnd = Date(timeIntervalSinceNow: delay + timing.hold - timing.delay)
                        dustTimer = Self.schedule(after: delay) { [weak self] in self?.beginDust() }
                    }
                } else if restartExitEnd != nil {
                    restartExitEnd = nil
                    dustTimer?.invalidate(); dustTimer = nil
                    view.alphaValue = 1
                }
            }
            report(presentation, placement: placement)
            if let countdownTick {
                timer = Self.schedule(after: max(0.01, countdownTick)) { [weak self] in self?.render() }
            } else if model.simulating, let interval = model.tickInterval {
                timer = Self.schedule(after: interval) { [weak self] in self?.model.tick() }
            }
        } catch {
            Metrics.write(["event": "update-notice-error", "error": error.localizedDescription])
        }
    }

    /// The shared restart dust: seconds into the restart state it starts,
    /// and until Captures may quit.
    private static func restartTiming(reduced: Bool) -> (delay: Double, hold: Double) {
        let reply = try? UpdateNoticeBridge().request(["operation": "restart_dust", "card_width": 1,
            "card_height": 1, "origin_x": 0, "origin_y": 0, "reduced_motion": reduced])
        let number = { (key: String, fallback: Double) in
            ((reply?[key] as? NSNumber)?.doubleValue).map { $0 / 1000 } ?? fallback }
        return (number("delay_ms", 3), number("hold_ms", reduced ? 3 : 5.55))
    }

    /// The card, as the countdown left it, crumbles from where its restart
    /// bar drained, in a panel grown by the dust pad around a card that
    /// stays put (under Reduce Motion it leaves at once). Core Animation
    /// plays it, so it runs while termination holds the modal panel mode.
    private func beginDust() {
        dustTimer = nil
        guard let panel, let view, let card = view.card, dustOverlay == nil else { return }
        panel.ignoresMouseEvents = true
        let pad = PreviewMotionTables.shared.dustPad
        let scale = panel.backingScaleFactor
        let size = card.bounds.size
        guard !NativeMotion.reduceMotion, pad > 0,
              let source = Self.snapshot(view, scale: scale, card: card.frame,
                                         radius: tokens.number("r-xl")),
              let textures = try? DustTextures() else { view.alphaValue = 0; return }
        let origin = view.restartBar.map { card.convert(NSPoint(x: 0, y: $0.bounds.midY), from: $0) }
            ?? NSPoint(x: 24, y: size.height - 24)
        guard let reply = try? UpdateNoticeBridge().request(["operation": "restart_dust",
                  "card_width": size.width, "card_height": size.height, "origin_x": origin.x,
                  "origin_y": origin.y, "reduced_motion": false]),
              let raw = reply["particles"], let data = try? JSONSerialization.data(withJSONObject: raw),
              let particles = try? JSONDecoder().decode([ThumbnailDustParticle].self, from: data),
              let chips = try? textures.prepare(source: source, particles: particles, scale: scale,
                                                reference: false, darken: false),
              chips.count == particles.count, !particles.isEmpty
        else { view.alphaValue = 0; return }
        // Grow the panel around the card, on its screen: AppKit keeps a
        // panel below the menu bar and on screen, so place the card from the
        // frame it got. Chips rising past the menu bar's edge are cut there,
        // as the menu bar would cover them. The caret leaves with the card.
        let onScreen = panel.convertToScreen(card.convert(card.bounds, to: nil))
        var grown = onScreen.insetBy(dx: -pad, dy: -pad)
        if let screen = panel.screen ?? NSScreen.main { grown = grown.intersection(screen.frame) }
        CATransaction.begin(); CATransaction.setDisableActions(true)
        view.layer?.sublayers?.filter { $0.name == "update-caret" }.forEach { $0.removeFromSuperlayer() }
        panel.setFrame(grown, display: false)
        let frame = panel.frame
        view.frame = NSRect(origin: .zero, size: frame.size)
        card.setFrameOrigin(NSPoint(x: onScreen.minX - frame.minX, y: frame.maxY - onScreen.maxY))
        CATransaction.commit()
        let overlay = PreviewMotionOverlay(frame: card.frame.insetBy(dx: -pad, dy: -pad))
        view.addSubview(overlay, positioned: .above, relativeTo: card)
        DustDissolve.play(in: overlay.content, chips: chips, particles: particles, surface: source, pad: pad,
                          radius: tokens.number("r-xl"), scale: scale)
        // The chips are the card now: sharp pieces until the ash front
        // reaches them, so the card itself leaves at once.
        let hide = CABasicAnimation(keyPath: "opacity")
        hide.fromValue = 0; hide.toValue = 0
        hide.duration = 1; hide.fillMode = .forwards; hide.isRemovedOnCompletion = false
        card.layer?.add(hide, forKey: "update-dust-source")
        dustOverlay = overlay
        if let dustAt {
            // Workbench `--dust-at`: once committed (when the animations get
            // their begin times), hold the card and its chips that far in.
            CATransaction.flush()
            DispatchQueue.main.async { Self.hold(overlay: overlay, card: card, at: dustAt) }
        }
        Metrics.write(["event": "update-notice-dust", "chips": chips.count])
    }

    /// Hold the dust `seconds` after it began, from its committed animations.
    static func hold(overlay: PreviewMotionOverlay, card: NSView, at seconds: Double) {
        let chip = overlay.content.sublayers?.first?.animation(forKey: "transform")?.beginTime
        let fade = card.layer?.animation(forKey: "update-dust-source")?.beginTime
        for (layer, begin) in [(overlay.content, chip), (card.layer, fade)] {
            guard let layer, let begin else { continue }
            layer.speed = 0; layer.timeOffset = begin + seconds
        }
    }

    /// A failed restart: the card comes back as the notice renders again.
    private func endDust() {
        dustTimer?.invalidate(); dustTimer = nil
        dustOverlay?.removeFromSuperview(); dustOverlay = nil
        view?.card?.layer?.removeAnimation(forKey: "update-dust-source")
        panel?.ignoresMouseEvents = false
    }

    /// A flipped view's layers as drawn now, top-down, at `scale` (as the
    /// mini preview tests render their panel), cut to the card's rounded
    /// rect: its shadow would square the corners.
    private static func snapshot(_ view: NSView, scale: CGFloat, card: NSRect, radius: CGFloat) -> CGImage? {
        guard let whole = snapshot(view, scale: scale),
              let cropped = whole.cropping(to: card.applying(CGAffineTransform(scaleX: scale, y: scale)).integral),
              let space = CGColorSpace(name: CGColorSpace.sRGB),
              let context = CGContext(data: nil, width: cropped.width, height: cropped.height, bitsPerComponent: 8,
                                      bytesPerRow: cropped.width * 4, space: space,
                                      bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return nil }
        let bounds = CGRect(x: 0, y: 0, width: cropped.width, height: cropped.height)
        context.addPath(CGPath(roundedRect: bounds, cornerWidth: radius * scale, cornerHeight: radius * scale,
                               transform: nil))
        context.clip()
        context.draw(cropped, in: bounds)
        return context.makeImage()
    }

    private static func snapshot(_ view: NSView, scale: CGFloat) -> CGImage? {
        view.displayIfNeeded()
        guard let layer = view.layer else { return nil }
        let width = Int((view.bounds.width * scale).rounded()), height = Int((view.bounds.height * scale).rounded())
        guard width > 0, height > 0, let space = CGColorSpace(name: CGColorSpace.sRGB),
              let context = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8,
                                      bytesPerRow: width * 4, space: space,
                                      bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return nil }
        context.translateBy(x: 0, y: CGFloat(height))
        context.scaleBy(x: scale, y: -scale)
        layer.render(in: context)
        return context.makeImage()
    }

    private func report(_ p: UpdateNoticePresentation, placement: UpdateNoticePlacement) {
        let row: [String: Any] = [
            "visualState": p.visualState, "title": p.title, "description": p.description,
            "notes": p.notes != nil,
            "primary": p.primary.map { $0.label as Any } ?? NSNull(),
            "dismiss": p.dismiss.map { $0.label as Any } ?? NSNull(),
            "dismissBlocked": p.dismissBlocked, "cardHeight": p.cardHeight, "caret": placement.caret,
        ]
        guard !NSDictionary(dictionary: row).isEqual(to: lastReport) else { return }
        lastReport = row
        var event = row; event["event"] = "update-notice"
        Metrics.write(event)
    }

    deinit { timer?.invalidate(); dustTimer?.invalidate(); panel?.close() }
}
