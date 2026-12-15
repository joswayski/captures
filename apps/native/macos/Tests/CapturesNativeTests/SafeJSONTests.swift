import XCTest
@testable import CapturesNative

final class SafeJSONTests: XCTestCase {
    func testRejectsNonFiniteNumbersWithoutCrashing() {
        XCTAssertThrowsError(try SafeJSON.data(withJSONObject: ["x": Double.nan]))
        XCTAssertThrowsError(try SafeJSON.data(withJSONObject: ["y": Double.infinity]))
        XCTAssertThrowsError(try SafeJSON.data(withJSONObject: ["z": -Double.infinity]))
    }

    func testSerializesValidObjects() throws {
        let data = try SafeJSON.data(withJSONObject: ["ok": true, "n": 42], options: [.sortedKeys])
        XCTAssertEqual(String(decoding: data, as: UTF8.self), #"{"n":42,"ok":true}"#)
    }
}
