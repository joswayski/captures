import AppKit

/// The macOS download is a disk image. Launched from the image, Captures cannot
/// update in place; installed by dragging, it leaves the mounted image and the
/// downloaded .dmg behind. These launch steps move a disk-image launch into
/// Applications and tidy the installer away once Captures runs installed.
enum InstallerCleanup {
    struct MountedImage: Equatable {
        let imagePath: String
        let mountPoint: String
    }

    /// Before instance election. True when Captures relaunches from
    /// Applications and this process should exit.
    static func offerMoveToApplications(bundle: Bundle = .main) -> Bool {
        let source = originalURL(bundle.bundleURL)
        let resolvedPath = source.resolvingSymlinksInPath().path
        if applicationFolders.contains(where: { folder in
            let prefix = folder.resolvingSymlinksInPath().path
            return resolvedPath == prefix || resolvedPath.hasPrefix(prefix + "/")
        }) {
            return false
        }
        if !resolvedPath.hasPrefix("/Volumes/") {
            let values = try? source.resourceValues(forKeys: [.volumeIsEjectableKey, .volumeIsRemovableKey])
            if values?.volumeIsEjectable == false && values?.volumeIsRemovable == false {
                return false
            }
        }
        guard let identifier = bundle.bundleIdentifier,
              image(containing: source, in: mountedImages()) != nil,
              // An installed copy is already running; election forwards to it.
              !NSRunningApplication.runningApplications(withBundleIdentifier: identifier)
                  .contains(where: { $0.processIdentifier != getpid() })
        else { return false }
        NSApp.activate(ignoringOtherApps: true)
        let alert = NSAlert()
        alert.messageText = "Move Captures to Applications?"
        alert.informativeText = "Captures is running from its disk image, where it can’t update itself. "
            + "Move it to Applications and Captures cleans up the installer for you."
        alert.addButton(withTitle: "Move to Applications")
        alert.addButton(withTitle: "Not Now")
        guard alert.runModal() == .alertFirstButtonReturn else { return false }
        do {
            try relaunch(try install(source))
            return true
        } catch {
            let failure = NSAlert()
            failure.alertStyle = .warning
            failure.messageText = "Captures Couldn’t Be Moved"
            failure.informativeText = "\(error.localizedDescription)\n\n"
                + "Drag Captures to the Applications folder in the disk image window instead."
            failure.runModal()
            return false
        }
    }

    /// After launch from an installed copy: ejects disk images that carry this
    /// app and offers to move their downloaded .dmg files to the Trash.
    static func cleanUpInstaller(bundle: Bundle = .main) {
        guard let identifier = bundle.bundleIdentifier else { return }
        let bundleURL = originalURL(bundle.bundleURL)
        DispatchQueue.global(qos: .utility).async {
            let mounted = mountedImages()
            guard image(containing: bundleURL, in: mounted) == nil else { return }
            let ejected = installers(of: identifier, named: bundleURL.lastPathComponent, in: mounted)
                .filter(eject)
            let downloads = Array(Set(ejected.map(\.imagePath))).sorted()
            guard !downloads.isEmpty else { return }
            DispatchQueue.main.async { offerTrash(downloads) }
        }
    }

    private static func offerTrash(_ paths: [String]) {
        NSApp.activate(ignoringOtherApps: true)
        let alert = NSAlert()
        alert.messageText = "Move the Captures Installer to the Trash?"
        alert.informativeText = paths.count == 1
            ? "Captures is installed, so “\((paths[0] as NSString).lastPathComponent)” is no longer needed."
            : "Captures is installed, so its downloaded installers are no longer needed."
        alert.addButton(withTitle: "Move to Trash")
        alert.addButton(withTitle: "Keep")
        guard alert.runModal() == .alertFirstButtonReturn else { return }
        NSWorkspace.shared.recycle(paths.map { URL(fileURLWithPath: $0) })
    }

    static let applicationFolders = [
        URL(fileURLWithPath: "/Applications"),
        FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Applications"),
    ]

    /// Copies the app into the first writable folder, replacing an older copy
    /// there only once the new copy is complete, and returns the installed bundle.
    static func install(_ source: URL, into folders: [URL] = applicationFolders) throws -> URL {
        let files = FileManager.default
        var failure: Error = CocoaError(.fileWriteNoPermission)
        for folder in folders {
            let destination = folder.appendingPathComponent(source.lastPathComponent)
            let staged = folder.appendingPathComponent(".\(UUID().uuidString)-\(source.lastPathComponent)")
            defer { try? files.removeItem(at: staged) }
            do {
                try files.createDirectory(at: folder, withIntermediateDirectories: true)
                try files.copyItem(at: source, to: staged)
                // The user already opened this copy; skip a second
                // "downloaded from the Internet" prompt for the installed one.
                run("/usr/bin/xattr", ["-dr", "com.apple.quarantine", staged.path])
                if files.fileExists(atPath: destination.path) {
                    _ = try files.replaceItemAt(destination, withItemAt: staged)
                } else {
                    try files.moveItem(at: staged, to: destination)
                }
                return destination
            } catch { failure = error }
        }
        throw failure
    }

    /// Opens the installed app once this process has exited, so it wins
    /// instance election and the disk image is no longer busy.
    private static func relaunch(_ app: URL) throws {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/bin/sh")
        process.arguments = ["-c", #"i=0; while /bin/kill -0 "$1" 2>/dev/null && [ "$i" -lt 300 ]; do /bin/sleep 0.2; i=$((i + 1)); done; exec /usr/bin/open "$2""#,
                             "sh", String(getpid()), app.path]
        try process.run()
    }

    private static let securityFramework: UnsafeMutableRawPointer? =
        dlopen("/System/Library/Frameworks/Security.framework/Security", RTLD_LAZY)

    /// Gatekeeper may run a quarantined app from a randomized read-only copy
    /// (App Translocation); this returns where the user actually opened it.
    static func originalURL(_ url: URL) -> URL {
        typealias IsTranslocated = @convention(c)
            (CFURL, UnsafeMutablePointer<Bool>, UnsafeMutablePointer<Unmanaged<CFError>?>?) -> DarwinBoolean
        typealias OriginalPath = @convention(c)
            (CFURL, UnsafeMutablePointer<Unmanaged<CFError>?>?) -> Unmanaged<CFURL>?
        guard let security = securityFramework,
              let isSymbol = dlsym(security, "SecTranslocateIsTranslocatedURL"),
              let originalSymbol = dlsym(security, "SecTranslocateCreateOriginalPathForURL")
        else { return url }
        var translocated = false
        guard unsafeBitCast(isSymbol, to: IsTranslocated.self)(url as CFURL, &translocated, nil).boolValue,
              translocated,
              let original = unsafeBitCast(originalSymbol, to: OriginalPath.self)(url as CFURL, nil)
        else { return url }
        return original.takeRetainedValue() as URL
    }

    static func mountedImages() -> [MountedImage] {
        guard let data = run("/usr/bin/hdiutil", ["info", "-plist"]) else { return [] }
        return parse(data)
    }

    /// Mount points from `hdiutil info -plist`.
    static func parse(_ data: Data) -> [MountedImage] {
        guard let info = try? PropertyListSerialization.propertyList(from: data, format: nil) as? [String: Any],
              let images = info["images"] as? [[String: Any]] else { return [] }
        return images.flatMap { image -> [MountedImage] in
            guard let path = image["image-path"] as? String else { return [] }
            let entities = image["system-entities"] as? [[String: Any]] ?? []
            return entities.compactMap { entity in
                (entity["mount-point"] as? String).map { MountedImage(imagePath: path, mountPoint: $0) }
            }
        }
    }

    /// The mounted image `bundleURL` runs from, if any.
    static func image(containing bundleURL: URL, in images: [MountedImage]) -> MountedImage? {
        let path = bundleURL.resolvingSymlinksInPath().path
        return images.first { image in
            let mount = URL(fileURLWithPath: image.mountPoint).resolvingSymlinksInPath().path
            return path.hasPrefix(mount.hasSuffix("/") ? mount : mount + "/")
        }
    }

    /// Mounted images whose top level holds `name` with this bundle identifier.
    /// Reads only that bundle, never lists the volume.
    static func installers(of identifier: String, named name: String,
                           in images: [MountedImage]) -> [MountedImage] {
        images.filter { image in
            Bundle(path: (image.mountPoint as NSString).appendingPathComponent(name))?
                .bundleIdentifier == identifier
        }
    }

    private static func eject(_ image: MountedImage) -> Bool {
        run("/usr/bin/hdiutil", ["detach", image.mountPoint]) != nil
    }

    /// Standard output of a successful run, or nil.
    @discardableResult
    private static func run(_ tool: String, _ arguments: [String]) -> Data? {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: tool)
        process.arguments = arguments
        let output = Pipe()
        process.standardOutput = output
        process.standardError = FileHandle.nullDevice
        guard (try? process.run()) != nil else { return nil }
        let data = output.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        return process.terminationStatus == 0 ? data : nil
    }
}
