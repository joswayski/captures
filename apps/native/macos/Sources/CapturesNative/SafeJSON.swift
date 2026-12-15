import Foundation

enum SafeJSONError: Error {
    case invalidObject
}

/// Validates JSON objects before calling `JSONSerialization.data(withJSONObject:)`,
/// turning non-finite floats or unsupported values into a catchable Swift error
/// instead of an uncatchable Objective-C `NSInvalidArgumentException`.
enum SafeJSON {
    static func data(
        withJSONObject object: Any,
        options: JSONSerialization.WritingOptions = []
    ) throws -> Data {
        guard JSONSerialization.isValidJSONObject(object) else {
            throw SafeJSONError.invalidObject
        }
        return try JSONSerialization.data(withJSONObject: object, options: options)
    }
}
