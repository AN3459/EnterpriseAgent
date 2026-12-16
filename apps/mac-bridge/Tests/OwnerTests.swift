import XCTest

@testable import BridgeCore

final class OwnerTests: XCTestCase {
  func testFence() throws {
    let o = ConsoleOwner()
    XCTAssertThrowsError(try o.grant(1, ms: 1000))
    o.giveBack(clean: true)
    try o.grant(1, ms: 1000)
    try o.accept(1, seq: 1)
    XCTAssertThrowsError(try o.accept(1, seq: 1))
    XCTAssertThrowsError(try o.grant(2, ms: 1000))
    o.stop()
    XCTAssertFalse(o.permits(1))
    XCTAssertThrowsError(try o.accept(1, seq: 2))
    o.giveBack(clean: true)
    XCTAssertThrowsError(try o.grant(1, ms: 1000))
  }
  func testUncertainEffectNeverRepeats() throws {
    let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: dir) }
    let id = UUID()
    var count = 0
    let journal = try ReceiptStore(dir)
    XCTAssertThrowsError(
      try journal.perform(id) {
        count += 1
        return false
      })
    XCTAssertThrowsError(
      try ReceiptStore(dir).perform(id) {
        count += 1
        return true
      })
    XCTAssertEqual(count, 1)
    try journal.perform(UUID()) { true }
  }
}
extension OwnerTests {
  func testSigningRules() throws {
    XCTAssertThrowsError(try TrustedConnection.requirement("ABCDEFGHIJ", id: "untrusted"))
    XCTAssertThrowsError(
      try TrustedConnection.requirement("bad", id: "com.enterpriseagent.controller"))
    XCTAssertTrue(
      try TrustedConnection.requirement("ABCDEFGHIJ", id: "com.enterpriseagent.controller")
        .contains("anchor apple generic"))
  }
}
