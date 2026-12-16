import CoreGraphics
import XCTest

@testable import BridgeCore

final class PilotTests: XCTestCase {
  func testEnvelope() throws {
    let g = PilotGrant(
      host: "mini", instance: "i", nonce: UUID().uuidString, request: UUID().uuidString,
      generation: 7, epoch: 41, input: 2, expires: 9000)
    let c = PilotCommand(
      kind: "execute", host: "mini", department: "design", grant: g, run: "job",
      operation: "export", effect: UUID().uuidString)
    try c.validate(host: "mini", department: "design", instance: "i", generation: 7, now: 1000)
    for (host, dept, instance, generation, now) in [
      ("other", "design", "i", 7, 1000), ("mini", "other", "i", 7, 1000),
      ("mini", "design", "old", 7, 1000),
      ("mini", "design", "i", 8, 1000), ("mini", "design", "i", 7, 999),
      ("mini", "design", "i", 7, 9000),
    ] {
      XCTAssertThrowsError(
        try c.validate(
          host: host, department: dept, instance: instance, generation: Int64(generation),
          now: Int64(now)))
    }
    let invalid = PilotCommand(
      kind: "execute", host: "mini", department: "design", grant: g, run: "job",
      operation: "script", effect: UUID().uuidString)
    XCTAssertThrowsError(
      try invalid.validate(
        host: "mini", department: "design", instance: "i", generation: 7, now: 1000))
    XCTAssertNil(Pilot(owner: ConsoleOwner(), monitoring: false))
  }
  func testFixturePDFRoundTrip() throws {
    let data = try FixtureExport.render()
    XCTAssertTrue(data.starts(with: Data("%PDF-".utf8)))
    let provider = try XCTUnwrap(CGDataProvider(data: data as CFData))
    XCTAssertEqual(CGPDFDocument(provider)?.numberOfPages, 1)
  }
}
