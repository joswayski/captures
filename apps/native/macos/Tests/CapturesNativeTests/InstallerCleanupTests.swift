import XCTest
@testable import CapturesNative

final class InstallerCleanupTests: XCTestCase {
    func testFindsTheImageAnAppRunsFromWithoutMatchingSiblingVolumes() throws {
        let plist: [String: Any] = ["images": [
            ["image-path": "/Users/me/Downloads/Captures 1.dmg",
             "system-entities": [["dev-entry": "/dev/disk5"], ["mount-point": "/Volumes/Captures 1"]]],
            ["image-path": "/Users/me/Downloads/Captures-macOS-Apple-Silicon.dmg",
             "system-entities": [["mount-point": "/Volumes/Captures"]]],
            ["image-path": "/Users/me/unmounted.dmg", "system-entities": [["dev-entry": "/dev/disk7"]]],
        ]]
        let images = InstallerCleanup.parse(
            try PropertyListSerialization.data(fromPropertyList: plist, format: .xml, options: 0))
        XCTAssertEqual(images.map(\.mountPoint), ["/Volumes/Captures 1", "/Volumes/Captures"])
        let fromImage = InstallerCleanup.image(
            containing: URL(fileURLWithPath: "/Volumes/Captures/Captures.app"), in: images)
        XCTAssertEqual(fromImage?.imagePath, "/Users/me/Downloads/Captures-macOS-Apple-Silicon.dmg")
        XCTAssertNil(InstallerCleanup.image(
            containing: URL(fileURLWithPath: "/Volumes/CapturesOld/Captures.app"), in: images))
        XCTAssertNil(InstallerCleanup.image(
            containing: URL(fileURLWithPath: "/Applications/Captures.app"), in: images))
        XCTAssertEqual(InstallerCleanup.parse(Data("not a plist".utf8)), [])
    }

    func testInstallSkipsUnwritableFoldersAndReplacesAnOlderCopy() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer {
            try? FileManager.default.setAttributes([.posixPermissions: 0o755],
                                                   ofItemAtPath: root.appendingPathComponent("locked").path)
            try? FileManager.default.removeItem(at: root)
        }
        let source = root.appendingPathComponent("image/Captures.app")
        try FileManager.default.createDirectory(at: source.appendingPathComponent("Contents"),
                                                withIntermediateDirectories: true)
        try Data("new".utf8).write(to: source.appendingPathComponent("Contents/marker"))
        let locked = root.appendingPathComponent("locked")
        try FileManager.default.createDirectory(at: locked, withIntermediateDirectories: true)
        try FileManager.default.setAttributes([.posixPermissions: 0o555], ofItemAtPath: locked.path)
        let user = root.appendingPathComponent("user")
        let old = user.appendingPathComponent("Captures.app/Contents")
        try FileManager.default.createDirectory(at: old, withIntermediateDirectories: true)
        try Data("old".utf8).write(to: old.appendingPathComponent("stale"))

        let installed = try InstallerCleanup.install(source, into: [locked, user])

        XCTAssertEqual(installed.path, user.appendingPathComponent("Captures.app").path)
        XCTAssertEqual(try Data(contentsOf: installed.appendingPathComponent("Contents/marker")), Data("new".utf8))
        XCTAssertFalse(FileManager.default.fileExists(atPath: installed.appendingPathComponent("Contents/stale").path))
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: user.path), ["Captures.app"])
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: locked.path), [])
        XCTAssertTrue(FileManager.default.fileExists(atPath: source.path))
    }
}
