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
    XCTAssertEqual(journal.state(id), .unknown)
    XCTAssertFalse(try ReceiptStore(dir).ready())
    XCTAssertThrowsError(
      try ReceiptStore(dir).perform(UUID()) {
        XCTFail()
        return true
      })
  }
  func testDurableReceipts() throws {
    let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: dir) }
    let journal = try ReceiptStore(dir)
    let id = UUID()
    XCTAssertEqual(journal.state(id), .absent)
    try journal.perform(id) { true }
    XCTAssertEqual(try ReceiptStore(dir).state(id), .observed)
    XCTAssertThrowsError(
      try journal.perform(id) {
        XCTFail()
        return true
      })
    try journal.perform(UUID()) { true }
    try Data("observed".utf8).write(to: dir.appendingPathComponent(id.uuidString))
    XCTAssertFalse(try journal.ready())
    XCTAssertThrowsError(
      try journal.perform(UUID()) {
        XCTFail()
        return true
      })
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

extension OwnerTests {
  func testExchangeRejectsAlteredCommandAndReplay() throws {
    let client = Challenge()
    let host = Challenge()
    let other = Challenge()
    try client.pair(with: host.offer)
    try host.pair(with: client.offer)
    try other.pair(with: client.offer)
    let tag = try client.sign(Data("desktop_v1/1/health".utf8))
    XCTAssertThrowsError(try other.verify(tag, seq: 1, command: "health"))
    XCTAssertThrowsError(try host.verify(tag, seq: 1, command: "other"))
    try host.verify(tag, seq: 1, command: "health")
    XCTAssertThrowsError(try host.verify(tag, seq: 1, command: "health"))
    XCTAssertThrowsError(try host.pair(with: other.offer))
  }
}

extension OwnerTests {
  func testMenuResourcesMatchForAllLocales() throws {
    let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
      .deletingLastPathComponent().appendingPathComponent("Resources")
    var keys: Set<String>?
    for language in ["en", "zh-Hans", "ja"] {
      let data = try Data(
        contentsOf: root.appendingPathComponent("\(language).lproj/Localizable.strings"))
      let map = try XCTUnwrap(
        PropertyListSerialization.propertyList(from: data, format: nil) as? [String: String])
      XCTAssertTrue(map.values.allSatisfy { !$0.isEmpty })
      for required in [
        "takeoverStats", "human_owned", "quarantined", "busy", "testReady",
        "reviewLocal", "reviewProof", "recordReview", "nothingPending",
        "take", "pause", "return", "review", "input", "verifyInput", "verifyCapture", "verify",
        "capture",
      ] {
        XCTAssertNotNil(map[required])
      }
      if let previous = keys { XCTAssertEqual(previous, Set(map.keys)) }
      keys = Set(map.keys)
    }
  }
}

extension OwnerTests {
  @MainActor func testAsyncProbeKeepsFenceUntilReadback() async throws {
    let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: dir) }
    let journal = try ReceiptStore(dir)
    let id = UUID()
    try await journal.performProbe(id) {
      await Task.yield()
      XCTAssertFalse(try journal.ready())
      XCTAssertThrowsError(
        try journal.perform(UUID()) {
          XCTFail()
          return true
        })
    }
    XCTAssertEqual(journal.state(id), .observed)
    do {
      try await journal.performProbe(UUID()) { throw Failure.stale }
      XCTFail()
    } catch Failure.unknown {}
    XCTAssertFalse(try journal.ready())
    XCTAssertFalse(FixtureDriver.isProbeEvent(source: 0, marker: FixtureDriver.marker))
    XCTAssertFalse(FixtureDriver.isProbeEvent(source: Int64(getpid()), marker: 0))
    XCTAssertTrue(FixtureDriver.isProbeEvent(source: Int64(getpid()), marker: FixtureDriver.marker))
  }
}

extension OwnerTests {
  func testWindowFenceWithNegativeOriginAndRetina() throws {
    func snapshot(x: CGFloat = -700, pixels: CGFloat = 2880, display: UInt32 = 2) -> InputGuard {
      InputGuard(
        display: display, bounds: CGRect(x: -1440, y: -120, width: 1440, height: 900),
        pixels: CGSize(width: pixels, height: 1800),
        field: CGRect(x: x + 20, y: 25, width: 320, height: 30),
        window: CGRect(x: x, y: 0, width: 360, height: 140))
    }
    let original = snapshot()
    XCTAssertEqual(try original.target(), CGPoint(x: -520, y: 40))
    try original.revalidate(snapshot(), sameElement: true)
    XCTAssertThrowsError(try original.revalidate(snapshot(), sameElement: false))
    XCTAssertThrowsError(try original.revalidate(snapshot(x: -701), sameElement: true))
    XCTAssertThrowsError(try original.revalidate(snapshot(pixels: 1440), sameElement: true))
    XCTAssertThrowsError(try original.revalidate(snapshot(display: 3), sameElement: true))
    XCTAssertThrowsError(try snapshot(x: -50).target())
    XCTAssertThrowsError(try snapshot(x: .nan).target())
  }
}

extension OwnerTests {
  func testExpiryRequiresHumanCleanupAndCannotBeRenewed() async throws {
    let owner = ConsoleOwner()
    owner.giveBack(clean: true)
    try owner.grant(10, ms: 1000)
    owner.giveBack(clean: true)
    XCTAssertEqual(owner.status, "busy")
    XCTAssertThrowsError(try owner.grant(11, ms: 1000))
    XCTAssertThrowsError(try owner.heartbeat(9, ms: 8000))
    XCTAssertThrowsError(try owner.heartbeat(10, ms: 8001))
    try owner.heartbeat(10, ms: 1)
    try await Task.sleep(for: .milliseconds(15))
    XCTAssertEqual(owner.status, "quarantined")
    XCTAssertThrowsError(try owner.heartbeat(10, ms: 500))
    XCTAssertThrowsError(try owner.grant(11, ms: 1000))
    owner.stop()
    owner.giveBack(clean: false)
    XCTAssertThrowsError(try owner.grant(11, ms: 1000))
    owner.giveBack(clean: true)
    try owner.grant(11, ms: 2000)
    for seq in 1...6 { try owner.accept(11, seq: seq) }
    XCTAssertThrowsError(try owner.accept(11, seq: 7))
    owner.stop()
    XCTAssertFalse(owner.permits(11))
  }
}

extension OwnerTests {
  func testLocalReviewNeverReplaysOrConfirmsAnEffect() throws {
    let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: dir) }
    let id = UUID()
    let proof = String(repeating: "a", count: 64)
    let journal = try ReceiptStore(dir)
    var calls = 0
    do {
      try journal.perform(id) {
        calls += 1
        do { try journal.review(id, proof: proof); XCTFail("in flight") } catch {}
        return false
      }
      XCTFail("unverified effect")
    } catch {}
    XCTAssertEqual(try journal.unresolved(), [id])
    XCTAssertThrowsError(try journal.review(id, proof: "wrong"))
    try journal.review(id, proof: proof)
    let restarted = try ReceiptStore(dir)
    XCTAssertEqual(restarted.state(id), .reviewed)
    XCTAssertTrue(try restarted.ready())
    XCTAssertThrowsError(try restarted.review(id, proof: proof))
    XCTAssertThrowsError(try restarted.perform(id) { calls += 1; return true })
    XCTAssertEqual(calls, 1)
    let bad = UUID()
    try Data("malformed".utf8).write(to: dir.appendingPathComponent(bad.uuidString))
    XCTAssertThrowsError(try restarted.review(bad, proof: proof))
    XCTAssertFalse(try restarted.ready())
  }
}

extension OwnerTests {
  func testJournalRejectsAliasOrAccessibleDirectory() throws {
    let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    let alias = dir.appendingPathExtension("link")
    defer {
      try? FileManager.default.removeItem(at: alias)
      try? FileManager.default.removeItem(at: dir)
    }
    _ = try ReceiptStore(dir)
    try FileManager.default.createSymbolicLink(at: alias, withDestinationURL: dir)
    XCTAssertThrowsError(try ReceiptStore(alias))
    try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: dir.path)
    XCTAssertThrowsError(try ReceiptStore(dir))
  }
}

extension OwnerTests {
  func testMonitorLossAndRepeatedPhysicalActivity() throws {
    let owner = ConsoleOwner()
    XCTAssertNil(owner.takeoverSummary().p95)
    owner.detectedInput(at: .now)
    XCTAssertEqual(owner.takeoverSummary().count, 0)
    for epoch in 1...32 {
      owner.giveBack(clean: true)
      try owner.grant(UInt64(epoch), ms: 2000)
      owner.detectedInput(at: .now)
      owner.detectedInput(at: .now)
      XCTAssertFalse(owner.permits(UInt64(epoch)))
      XCTAssertThrowsError(try owner.accept(UInt64(epoch), seq: 1))
    }
    XCTAssertEqual(owner.takeoverSummary().count, 32)
    XCTAssertNotNil(owner.takeoverSummary().p95)
    owner.giveBack(clean: true)
    try owner.grant(33, ms: 2000)
    owner.lostMonitor()
    owner.giveBack(clean: true)
    XCTAssertEqual(owner.status, "quarantined")
    XCTAssertThrowsError(try owner.grant(34, ms: 2000))
  }
}
