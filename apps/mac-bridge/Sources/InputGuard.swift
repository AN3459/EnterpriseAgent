import AppKit

/// Bounds stay in global Quartz points. Display pixels are only a topology
/// fingerprint and must never be reused as input coordinates.
struct InputGuard: Equatable {
  let display: CGDirectDisplayID
  let bounds: CGRect
  let pixels: CGSize
  let field: CGRect
  let window: CGRect

  func target() throws -> CGPoint {
    for r in [bounds, window, field] {
      guard r.origin.x.isFinite, r.origin.y.isFinite, r.size.width.isFinite,
        r.size.height.isFinite, r.size.width > 0, r.size.height > 0
      else { throw Failure.stale }
    }
    guard display != 0, pixels.width > 0, pixels.height > 0, pixels.width.isFinite,
      pixels.height.isFinite, bounds.contains(window), window.contains(field)
    else {
      throw Failure.stale
    }
    return CGPoint(x: field.midX, y: field.midY)
  }

  func revalidate(_ current: InputGuard, sameElement: Bool) throws {
    guard current == self, sameElement else { throw Failure.stale }
    _ = try current.target()
  }
}

extension FixtureDriver {
  func geometry(_ node: AXUIElement) throws -> InputGuard {
    func frame(_ element: AXUIElement) throws -> CGRect {
      var origin = CGPoint.zero
      var size = CGSize.zero
      guard let pos = attr(element, kAXPositionAttribute),
        let dimensions = attr(element, kAXSizeAttribute),
        CFGetTypeID(pos) == AXValueGetTypeID(), CFGetTypeID(dimensions) == AXValueGetTypeID(),
        AXValueGetValue(pos as! AXValue, .cgPoint, &origin),
        AXValueGetValue(dimensions as! AXValue, .cgSize, &size)
      else { throw Failure.stale }
      return CGRect(origin: origin, size: size)
    }
    guard let parent = attr(node, kAXWindowAttribute),
      CFGetTypeID(parent) == AXUIElementGetTypeID()
    else { throw Failure.stale }
    let window = try frame(parent as! AXUIElement)
    var ids = [CGDirectDisplayID](repeating: 0, count: 2)
    var count: UInt32 = 0
    guard CGGetDisplaysWithRect(window, 2, &ids, &count) == .success, count == 1,
      let mode = CGDisplayCopyDisplayMode(ids[0])
    else { throw Failure.stale }
    return InputGuard(
      display: ids[0], bounds: CGDisplayBounds(ids[0]),
      pixels: CGSize(width: mode.pixelWidth, height: mode.pixelHeight), field: try frame(node),
      window: window)
  }
  func checkTarget(_ node: AXUIElement, _ baseline: InputGuard) throws {
    let point = try baseline.target()
    let system = AXUIElementCreateSystemWide()
    AXUIElementSetMessagingTimeout(system, 0.15)
    var hit: AXUIElement?
    guard
      AXUIElementCopyElementAtPosition(system, Float(point.x), Float(point.y), &hit) == .success,
      let hit
    else { throw Failure.stale }
    try baseline.revalidate(geometry(node), sameElement: CFEqual(hit, node))
    guard owner.permits(epoch), app.isActive, !app.isTerminated else { throw Failure.stale }
  }
}
