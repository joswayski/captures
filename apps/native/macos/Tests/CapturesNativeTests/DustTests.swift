import XCTest
import AppKit
import QuartzCore
@testable import CapturesNative

final class DustTests: XCTestCase {
    func testSwiftPosesMatchShippingTypeScriptAtDelayBoundaries() throws {
        struct Oracle: Decodable {
            let particles: [ThumbnailDustParticle]
            let times: [Double]
            let poses: [[ThumbnailDustVisual]]
        }
        let url = Bundle.module.url(forResource: "poses", withExtension: "json")!
        let fixture = try JSONDecoder().decode(Oracle.self, from: Data(contentsOf: url))
        for (index, time) in fixture.times.enumerated() {
            for (particleIndex, particle) in fixture.particles.enumerated() {
                let actual = thumbnailDustVisualAt(particle, elapsedMs: time)
                let expected = fixture.poses[index][particleIndex]
                XCTAssertEqual(actual.dx, expected.dx, accuracy: 1e-8)
                XCTAssertEqual(actual.dy, expected.dy, accuracy: 1e-8)
                XCTAssertEqual(actual.rotate, expected.rotate, accuracy: 1e-8)
                XCTAssertEqual(actual.opacity, expected.opacity, accuracy: 1e-8)
                XCTAssertEqual(actual.scale, expected.scale, accuracy: 1e-8)
                XCTAssertEqual(actual.ash, expected.ash, accuracy: 1e-8)
                XCTAssertEqual(actual.round, expected.round, accuracy: 1e-8)
            }
        }
    }

    func testGooNecksMatchTheSharedRustNecks() throws {
        // The Rust particles (FFI); expected values from
        // `preview_motion::dust_bridge_at` for the same chips and times.
        let particles = PreviewMotionTables.dustParticles(card: CGSize(width: 284, height: 160),
            image: CGSize(width: 284, height: 160), origin: CGPoint(x: 22.5, y: 22.5), seed: 7)
        let pairs = thumbnailDustNeighbours(particles)
        XCTAssertEqual(particles.count, 18 * 11)
        XCTAssertEqual(pairs.count, 17 * 11 + 18 * 10)
        let expected: [(Int, Double, [Double])] = [
            (41, 95 + 120, [183.53820804343925, 139.89049702007074, 7.683207504794312, 4.832664776793778,
                            10.942611502312417, 0.6768794855827075, 61.611111111111114, 14.545454545454545]),
            (100, 560 + 120, [373.2820898758467, 154.9928522290395, -6.841258287583932, 5.061172947135365,
                              10.784349695853432, 0.6396111659428861, 250.94444444444446, 29.09090909090909]),
            (1, 53 + 120, [128.2926601737281, 131.48052216515015, 0.3892588572375928, 12.666653728966317,
                           3.9442084517183806, 0.8282923155194019, 0, 13.045454545454545]),
        ]
        for (index, time, values) in expected {
            let neck = try XCTUnwrap(thumbnailDustBridgeAt(particles, pairs[index], elapsedMs: time))
            let actual = [neck.x, neck.y, neck.rotate, neck.width, neck.height, neck.opacity,
                          neck.sourceLeft, neck.sourceTop]
            for (a, e) in zip(actual, values) { XCTAssertEqual(a, e, accuracy: 1e-6, "pair \(index)") }
        }
        // No neck before either piece leaves, none once both are ash.
        for pair in pairs {
            let a = particles[pair.a], b = particles[pair.b]
            XCTAssertNil(thumbnailDustBridgeAt(particles, pair, elapsedMs: min(a.delayMs, b.delayMs)))
            XCTAssertNil(thumbnailDustBridgeAt(particles, pair,
                elapsedMs: max(a.delayMs, b.delayMs) + max(a.durationMs, b.durationMs)))
        }
    }

    func testCoverCropDoesNotStretchAndSnapsBothEdges() {
        let source = CGSize(width: 397, height: 251)
        let target = CGSize(width: 568, height: 320)
        let floating = thumbnailCoverRect(source: source, target: target, snapToPixels: false)
        XCTAssertEqual(floating.width, 568, accuracy: 1e-8)
        XCTAssertEqual(floating.height, 359.1133501259446, accuracy: 1e-8)
        XCTAssertEqual(floating.minY, -19.5566750629723, accuracy: 1e-8)
        let snapped = thumbnailCoverRect(source: source, target: target, snapToPixels: true)
        XCTAssertEqual(snapped, CGRect(x: 0, y: -20, width: 568, height: 360))
    }

    func testVImageChipsMatchCoreImageAtBothScales() throws {
        try checkChips(flippedParent: false)
    }

    func testVImageChipsMatchCoreImageUnderFlippedPreviewParent() throws {
        try checkChips(flippedParent: true)
    }

    private func checkChips(flippedParent: Bool) throws {
        let textures: DustTextures
        do { textures = try DustTextures() }
        catch NativeError.noMetal { throw XCTSkip("A Metal device is required for the Core Image reference chips") }
        let particles = try DustFixture.load().particles
        for scale in [CGFloat(1), CGFloat(2)] {
            let source = PreviewView.fixtureImage(scale: scale)
            let reference = try textures.prepare(source: source, particles: particles, scale: scale, reference: true)
            let chips = try textures.prepare(source: source, particles: particles, scale: scale, reference: false)
            XCTAssertEqual(chips.count, reference.count)
            var totalError = 0, channelCount = 0, largeErrors = 0, nonzero = 0
            for (index, pair) in zip(chips, reference).enumerated() {
                let (a, b) = pair
                var prefix: URL?
                if [0, 42, 100, 197].contains(index),
                   let directory = ProcessInfo.processInfo.environment["CAPTURES_TEST_ARTIFACTS"] {
                    prefix = URL(fileURLWithPath: directory)
                        .appendingPathComponent("chip-\(index)-\(Int(scale))x-flipped-\(flippedParent)")
                }
                let actual = try pixels(a, scale: scale, flippedParent: flippedParent,
                    artifact: prefix?.appendingPathExtension("vimage.png"))
                let expected = try pixels(b, scale: scale, flippedParent: flippedParent,
                    artifact: prefix?.appendingPathExtension("reference.png"))
                XCTAssertEqual(actual.count, expected.count)
                for (x, y) in zip(actual, expected) {
                    guard x > 0 || y > 0 else { continue }
                    let difference = abs(Int(x) - Int(y))
                    totalError += difference
                    largeErrors += difference > 16 ? 1 : 0
                    nonzero += y > 0 ? 1 : 0
                    channelCount += 1
                }
            }
            print("Chip parity \(scale)x, flipped parent=\(flippedParent): mean error=\(Double(totalError) / Double(channelCount)), large-error fraction=\(Double(largeErrors) / Double(channelCount))")
            XCTAssertGreaterThan(nonzero, 1000, "Blank fixtures cannot pass parity")
            XCTAssertLessThanOrEqual(Double(totalError) / Double(channelCount), 2)
            XCTAssertLessThanOrEqual(Double(largeErrors) / Double(channelCount), 0.01)
        }
    }

    private func writePNG(_ image: CGImage, to url: URL) throws {
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        let bitmap = NSBitmapImageRep(cgImage: image)
        try XCTUnwrap(bitmap.representation(using: .png, properties: [:])).write(to: url)
    }

    private func pixels(_ chip: DustTextures.Chip, scale: CGFloat, flippedParent: Bool,
                        artifact: URL?) throws -> [UInt8] {
        let width = Int(ceil(chip.size.width * scale)), height = Int(ceil(chip.size.height * scale))
        var bytes = [UInt8](repeating: 0, count: width * height * 4)
        try bytes.withUnsafeMutableBytes { buffer in
            let context = CGContext(data: buffer.baseAddress, width: width, height: height,
                bitsPerComponent: 8, bytesPerRow: width * 4,
                space: CGColorSpace(name: CGColorSpace.sRGB)!,
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
            context.scaleBy(x: scale, y: scale)
            let parent = CALayer()
            parent.bounds = CGRect(origin: .zero, size: chip.size)
            parent.isGeometryFlipped = flippedParent
            let layer = CALayer()
            layer.frame = parent.bounds
            layer.contents = chip.image
            layer.contentsScale = scale
            parent.addSublayer(layer)
            parent.render(in: context)
            if let artifact {
                try writePNG(try XCTUnwrap(context.makeImage()), to: artifact)
            }
        }
        return bytes
    }
}
