import Accelerate
import CoreGraphics
import Foundation
import ImageIO
import CCapturesSettings

enum EditorImageDecoder {
    private static let maximumDimension = 16_384
    private static let maximumPixels = 100_000_000

    /// Return the cumulative decoded-pixel count before retaining another image.
    static func validateDimensions(width: Int, height: Int, retainedPixels: Int = 0) throws -> Int {
        guard width > 0, height > 0, width <= maximumDimension, height <= maximumDimension,
              retainedPixels >= 0, retainedPixels <= maximumPixels,
              width * height <= maximumPixels - retainedPixels else {
            throw AppBridgeError.backend(
                "Editor images are limited to 16,384 pixels per side and 100,000,000 decoded pixels.")
        }
        return retainedPixels + width * height
    }

    static func decode(_ url: URL) throws -> EditorDecodedImage {
        if url.pathExtension.lowercased() == "svg" {
            var response: UnsafeMutablePointer<CChar>?
            let frame = url.path.withCString { captures_editor_decode_image_v1($0, &response) }
            defer {
                if let frame { captures_editor_frame_free_v1(frame) }
                if let response { captures_settings_free_v1(response) }
            }
            guard let response else { throw AppBridgeError.invalidResponse }
            _ = try AppBridge.decode(Data(bytes: response, count: strlen(response)))
            var pixels = CapturesRegionPixels()
            guard let frame, captures_editor_frame_pixels_v1(frame, &pixels),
                  let data = pixels.data else { throw AppBridgeError.invalidResponse }
            let name = url.deletingPathExtension().lastPathComponent
                .trimmingCharacters(in: .whitespacesAndNewlines)
            return EditorDecodedImage(data: Data(bytes: data, count: pixels.length),
                width: Int(pixels.width), height: Int(pixels.height), bytesPerRow: pixels.bytes_per_row,
                name: name.isEmpty ? "Imported image" : name)
        }
        guard let source = CGImageSourceCreateWithURL(url as CFURL, [
            kCGImageSourceShouldCache: false,
        ] as CFDictionary) else {
            throw AppBridgeError.backend("\(url.lastPathComponent) could not be loaded.")
        }
        return try decode(source, name: url.deletingPathExtension().lastPathComponent)
    }

    static func decode(_ data: Data) throws -> EditorDecodedImage {
        guard let source = CGImageSourceCreateWithData(data as CFData, [
            kCGImageSourceShouldCache: false,
        ] as CFDictionary) else {
            throw AppBridgeError.backend("Clipboard image could not be loaded.")
        }
        return try decode(source, name: "Clipboard image")
    }

    private static func decode(_ source: CGImageSource, name: String) throws -> EditorDecodedImage {
        guard CGImageSourceGetCount(source) > 0,
        let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
        let sourceWidth = (properties[kCGImagePropertyPixelWidth] as? NSNumber)?.intValue,
        let sourceHeight = (properties[kCGImagePropertyPixelHeight] as? NSNumber)?.intValue,
        sourceWidth > 0, sourceHeight > 0 else {
            // Shipping's webview reports undecodable imports by file name.
            throw AppBridgeError.backend("\(name) could not be loaded.")
        }
        let orientation = (properties[kCGImagePropertyOrientation] as? NSNumber)?.intValue ?? 1
        let swapsAxes = [5, 6, 7, 8].contains(orientation)
        let width = swapsAxes ? sourceHeight : sourceWidth
        let height = swapsAxes ? sourceWidth : sourceHeight
        _ = try validateDimensions(width: width, height: height)
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: max(sourceWidth, sourceHeight),
            kCGImageSourceShouldCacheImmediately: true,
        ]
        guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary),
              image.width == width, image.height == height,
              let sourceColorSpace = image.colorSpace,
              sourceColorSpace.model != .unknown,
              let targetColorSpace = CGColorSpace(name: CGColorSpace.sRGB) else {
            throw AppBridgeError.backend(
                "The selected image has an unsupported or missing color description.")
        }
        let bytesPerRow = width * 4
        var pixels = Data(count: bytesPerRow * height)
        let rendered = pixels.withUnsafeMutableBytes { bytes -> Bool in
            guard let base = bytes.baseAddress,
                  let context = CGContext(data: base, width: width, height: height,
                    bitsPerComponent: 8, bytesPerRow: bytesPerRow, space: targetColorSpace,
                    bitmapInfo: CGBitmapInfo.byteOrder32Big.rawValue
                        | CGImageAlphaInfo.premultipliedLast.rawValue) else { return false }
            context.interpolationQuality = .high
            context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
            return true
        }
        guard rendered else { throw AppBridgeError.backend("The selected image could not be rendered.") }
        let alphaInfo = image.alphaInfo
        let isOpaque = alphaInfo == .none || alphaInfo == .noneSkipLast || alphaInfo == .noneSkipFirst
        if !isOpaque {
            let unpremultiplied = pixels.withUnsafeMutableBytes { bytes -> Bool in
                guard let base = bytes.baseAddress else { return false }
                let buffer = vImage_Buffer(
                    data: base,
                    height: vImagePixelCount(height),
                    width: vImagePixelCount(width),
                    rowBytes: bytesPerRow
                )
                return withUnsafePointer(to: buffer) { ptr in
                    vImageUnpremultiplyData_RGBA8888(ptr, ptr, vImage_Flags(kvImageNoFlags))
                        == kvImageNoError
                }
            }
            guard unpremultiplied else {
                throw AppBridgeError.backend("The selected image could not be rendered.")
            }
        }
        let name = name.trimmingCharacters(in: .whitespacesAndNewlines)
        return EditorDecodedImage(data: pixels, width: width, height: height,
                                  bytesPerRow: bytesPerRow,
                                  name: name.isEmpty ? "Imported image" : name)
    }
}
