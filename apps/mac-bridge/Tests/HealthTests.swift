import XCTest

@testable import BridgeCore

final class HealthTests: XCTestCase {
  func testNeverInfersReadiness() {
    for (i, expected) in [
      "no_console", "locked_or_unknown", "no_display", "permission_missing", "unpaired",
    ].enumerated() {
      XCTAssertEqual(
        Health(
          console: i > 0, unlocked: i > 1, display: i > 2, ax: i > 3, capture: false, listen: true,
          post: true
        ).status, expected)
    }
  }
}
