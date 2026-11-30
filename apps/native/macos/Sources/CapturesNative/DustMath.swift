import Foundation
#if canImport(CoreGraphics)
  import CoreGraphics
#endif

/// Top-left-origin cover destination in physical pixels. WebKit image elements
/// snap both fitted edges before sampling; Canvas/background dust stays floating.
public func thumbnailCoverRect(source: CGSize, target: CGSize, snapToPixels: Bool) -> CGRect {
  let factor = max(target.width / source.width, target.height / source.height)
  let width = source.width * factor
  let height = source.height * factor
  let x = (target.width - width) / 2
  let y = (target.height - height) / 2
  guard snapToPixels else { return CGRect(x: x, y: y, width: width, height: height) }
  // Negative halfway edges round toward positive infinity, as in WebKit.
  let left = floor(x + 0.5)
  let top = floor(y + 0.5)
  return CGRect(
    x: left, y: top, width: floor(x + width + 0.5) - left,
    height: floor(y + height + 0.5) - top)
}

public struct ThumbnailDustParticle: Codable {
  public let id: Int
  public let left, top, width, height: Double
  public let cardWidth, cardHeight: Double
  public let sourceLeft, sourceTop: Double
  public let surfaceWidth, surfaceHeight: Double
  public let surfaceOffsetX, surfaceOffsetY: Double
  public let dx, dy, rotate, delayMs, durationMs: Double
}

public struct ThumbnailDustVisual: Codable {
  public let opacity, dx, dy, rotate, scale: Double
  /// 0 draws the chip as a sharp piece of the card, 1 as its blurred chip.
  public let ash: Double
  /// Corner rounding as a fraction of half the chip's shorter side: 0 at rest.
  public let round: Double
}

private func bezier(_ t: Double, _ a: Double, _ b: Double) -> Double {
  let i = 1 - t
  return 3 * i * i * t * a + 3 * i * t * t * b + t * t * t
}

private func bezierDerivative(_ t: Double, _ a: Double, _ b: Double) -> Double {
  let i = 1 - t
  return 3 * i * i * a + 6 * i * t * (b - a) + 3 * t * t * (1 - b)
}

public func cubicBezierProgress(_ x1: Double, _ y1: Double, _ x2: Double, _ y2: Double, _ x: Double)
  -> Double
{
  if x <= 0 { return 0 }
  if x >= 1 { return 1 }
  var t = x
  for _ in 0..<8 {
    let delta = bezier(t, x1, x2) - x
    if abs(delta) < 1e-6 { return bezier(t, y1, y2) }
    let derivative = bezierDerivative(t, x1, x2)
    if abs(derivative) < 1e-6 { break }
    t = min(1, max(0, t - delta / derivative))
  }
  var low = 0.0
  var high = 1.0
  t = x
  for _ in 0..<12 {
    if bezier(t, x1, x2) < x { low = t } else { high = t }
    t = (low + high) / 2
  }
  return bezier(t, y1, y2)
}

private func mix(_ a: Double, _ b: Double, _ t: Double) -> Double { a + (b - a) * t }

private func opacityAt(_ t: Double) -> Double {
  let keys = [(0.0, 1.0), (0.14, 1.0), (0.5, 0.72), (0.82, 0.0), (1.0, 0.0)]
  if t <= 0 { return 1 }
  for index in 1..<keys.count where t <= keys[index].0 {
    let previous = keys[index - 1]
    let next = keys[index]
    return mix(previous.1, next.1, (t - previous.0) / (next.0 - previous.0))
  }
  return 0
}

/// Exact scalar port of thumbnailDustVisualAt: WAAPI eases the entire duration,
/// then linearly mixes the explicit keyframes.
public func thumbnailDustVisualAt(_ particle: ThumbnailDustParticle, elapsedMs: Double)
  -> ThumbnailDustVisual
{
  let local = elapsedMs - particle.delayMs
  if local <= 0 { return ThumbnailDustVisual(opacity: 1, dx: 0, dy: 0, rotate: 0, scale: 1, ash: 0, round: 0) }
  let linear = min(1, local / max(1, particle.durationMs))
  let t = cubicBezierProgress(0.28, 0, 0.12, 1, linear)
  let opacity = opacityAt(t)
  // Sharp until the front reaches the chip, ash 0.3 into its eased flight.
  let ash = min(1, t / 0.3)
  // Its corners round off as it breaks away (`DUST_ROUND`).
  let round = 0.5 * ash * ash * (3 - 2 * ash)
  if t <= 0.14 {
    let f = t / 0.14
    return ThumbnailDustVisual(
      opacity: opacity, dx: mix(0, particle.dx * 0.06, f), dy: mix(0, particle.dy * 0.06, f),
      rotate: mix(0, particle.rotate * 0.08, f), scale: mix(1, 0.98, f), ash: ash, round: round)
  }
  let f = (t - 0.14) / 0.86
  return ThumbnailDustVisual(
    opacity: opacity, dx: mix(particle.dx * 0.06, particle.dx, f),
    dy: mix(particle.dy * 0.06, particle.dy, f),
    rotate: mix(particle.rotate * 0.08, particle.rotate, f), scale: mix(0.98, 0.18, f), ash: ash, round: round)
}

/// Goo between neighbouring chips (`preview_motion::dust_bridge_at`): as one
/// breaks off, a neck of the card stretches from its edge to its
/// neighbour's, thins, and snaps once the edges are this far apart.
public let thumbnailDustGooReach = 8.0
private let thumbnailDustGooTuck = 1.5
public let thumbnailDustGooStrip = 3.0

/// Two chips sharing an edge: `b` right of `a`, or below it (`vertical`).
public struct ThumbnailDustNeighbours {
  public let a, b: Int
  public let vertical: Bool
}

/// Every pair of chips sharing an edge in the row-major chip grid.
public func thumbnailDustNeighbours(_ particles: [ThumbnailDustParticle]) -> [ThumbnailDustNeighbours] {
  guard let first = particles.first else { return [] }
  let cols = max(1, particles.prefix { $0.sourceTop == first.sourceTop }.count)
  var pairs: [ThumbnailDustNeighbours] = []
  for a in particles.indices {
    if (a + 1) % cols != 0, a + 1 < particles.count {
      pairs.append(ThumbnailDustNeighbours(a: a, b: a + 1, vertical: false))
    }
    if a + cols < particles.count { pairs.append(ThumbnailDustNeighbours(a: a, b: a + cols, vertical: true)) }
  }
  return pairs
}

/// A neck: the card strip `source*` (card points) across the shared edge,
/// drawn `width` × `height` around (`x`, `y`) in the padded dust layer,
/// turned `rotate` degrees as the chips are.
public struct ThumbnailDustBridge {
  public let x, y, rotate, width, height, opacity: Double
  public let sourceLeft, sourceTop, sourceWidth, sourceHeight: Double
}

private func posed(_ p: ThumbnailDustParticle, _ v: ThumbnailDustVisual, _ x: Double, _ y: Double)
  -> (Double, Double)
{
  let angle = v.rotate * .pi / 180
  let (sx, sy) = (x * v.scale, y * v.scale)
  return (
    p.left + p.width / 2 + v.dx + cos(angle) * sx - sin(angle) * sy,
    p.top + p.height / 2 + v.dy + sin(angle) * sx + cos(angle) * sy
  )
}

/// Port of `preview_motion::dust_bridge_at`.
public func thumbnailDustBridgeAt(
  _ particles: [ThumbnailDustParticle], _ pair: ThumbnailDustNeighbours, elapsedMs: Double
) -> ThumbnailDustBridge? {
  let a = particles[pair.a], b = particles[pair.b]
  guard elapsedMs > min(a.delayMs, b.delayMs) else { return nil }
  let va = thumbnailDustVisualAt(a, elapsedMs: elapsedMs)
  let vb = thumbnailDustVisualAt(b, elapsedMs: elapsedMs)
  let ash = max(va.ash, vb.ash)
  let from = pair.vertical ? posed(a, va, 0, a.height / 2) : posed(a, va, a.width / 2, 0)
  let to = pair.vertical ? posed(b, vb, 0, -b.height / 2) : posed(b, vb, -b.width / 2, 0)
  let gap = hypot(to.0 - from.0, to.1 - from.1)
  let stretch = gap / thumbnailDustGooReach
  guard stretch < 1, ash < 1 else { return nil }
  let melt = min(1, max(0, (ash - 0.6) / 0.4))
  let opacity = min(va.opacity, vb.opacity) * pow(1 - stretch, 1.5) * (1 - melt * melt * (3 - 2 * melt))
  guard opacity > 0 else { return nil }
  let ca = posed(a, va, 0, 0), cb = posed(b, vb, 0, 0)
  let along = atan2(cb.1 - ca.1, cb.0 - ca.0) * 180 / .pi
  let scale = min(va.scale, vb.scale)
  let length = gap + 2 * thumbnailDustGooTuck
  let x = (from.0 + to.0) / 2, y = (from.1 + to.1) / 2
  let half = thumbnailDustGooStrip / 2
  if pair.vertical {
    let edge = min(a.width, b.width)
    return ThumbnailDustBridge(
      x: x, y: y, rotate: along - 90, width: edge * scale * (0.85 - 0.5 * stretch), height: length,
      opacity: opacity, sourceLeft: a.sourceLeft, sourceTop: b.sourceTop - half, sourceWidth: edge,
      sourceHeight: thumbnailDustGooStrip)
  }
  let edge = min(a.height, b.height)
  return ThumbnailDustBridge(
    x: x, y: y, rotate: along, width: length, height: edge * scale * (0.85 - 0.5 * stretch),
    opacity: opacity, sourceLeft: b.sourceLeft - half, sourceTop: a.sourceTop,
    sourceWidth: thumbnailDustGooStrip, sourceHeight: edge)
}
