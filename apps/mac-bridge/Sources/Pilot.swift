import AppKit
import CoreText
import CryptoKit

/// Only the separately packaged fixture pilot implements this protocol.
struct PilotGrant: Codable, Equatable {
  let host, instance, nonce, request: String
  let generation, epoch, input, expires: Int64
}
struct PilotCommand: Codable, Equatable {
  let kind, host, department: String
  let grant: PilotGrant?
  let run, operation, effect: String?
  func validate(
    host expected: String, department domain: String, instance: String,
    generation: Int64, now: Int64
  ) throws {
    guard host == expected, department == domain, !host.isEmpty, !domain.isEmpty else {
      throw Failure.stale
    }
    if kind == "probe" {
      guard grant == nil && run == nil && operation == nil && effect == nil else {
        throw Failure.stale
      }
      return
    }
    guard ["reserve", "execute"].contains(kind), let g = grant, g.host == host,
      g.instance == instance,
      g.generation == generation, g.epoch > 0, g.input >= 0, g.expires > now,
      g.expires <= now + 8000, UUID(uuidString: g.nonce) != nil, UUID(uuidString: g.request) != nil,
      let run, !run.isEmpty, run.utf8.count <= 128,
      let operation, ["inspect", "edit_copy", "export"].contains(operation),
      let effect, UUID(uuidString: effect) != nil
    else { throw Failure.stale }
  }
}

/// Export is built entirely from the fixed synthetic fixture value. Never accept
/// a file path, input text, AX identifier, window number or launch command.
enum FixtureExport {
  static func render() throws -> Data {
    let data = NSMutableData()
    var bounds = CGRect(x: 0, y: 0, width: 320, height: 160)
    guard let consumer = CGDataConsumer(data: data),
      let ctx = CGContext(consumer: consumer, mediaBox: &bounds, nil)
    else { throw Failure.unavailable }
    ctx.beginPDFPage(nil)
    let line = CTLineCreateWithAttributedString(
      NSAttributedString(
        string: "EA Fixture · verified",
        attributes: [.font: CTFontCreateWithName("Helvetica" as CFString, 18, nil)]))
    ctx.textPosition = CGPoint(x: 24, y: 72)
    CTLineDraw(line, ctx)
    ctx.endPDFPage()
    ctx.closePDF()
    let result = data as Data
    guard result.count < 65536, let provider = CGDataProvider(data: result as CFData),
      let doc = CGPDFDocument(provider), doc.numberOfPages == 1,
      doc.page(at: 1)?.getBoxRect(.mediaBox) == bounds
    else { throw Failure.unknown }
    return result
  }
}

public final class Pilot {
  private let host, department, team: String
  private let owner: ConsoleOwner
  private let instance = UUID().uuidString
  private let generation = Int64(Date().timeIntervalSince1970 * 1000)
  private var pending: PilotCommand?
  public init?(owner: ConsoleOwner, monitoring: Bool) {
    let info = Bundle.main.infoDictionary
    guard monitoring, info?["EAFixturePilot"] as? Bool == true,
      let host = info?["EAHost"] as? String, let department = info?["EADepartment"] as? String,
      let team = info?["EATeam"] as? String
    else { return nil }
    self.host = host
    self.department = department
    self.team = team
    self.owner = owner
  }
  @MainActor func handle(_ bytes: Data) throws -> Data {
    let c = try JSONDecoder().decode(PilotCommand.self, from: bytes)
    let now = Int64(Date().timeIntervalSince1970 * 1000)
    try c.validate(
      host: host, department: department, instance: instance, generation: generation, now: now)
    guard Health.probe().status == "unpaired" else { throw Failure.unavailable }
    let dir = try FileManager.default.url(
      for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: true
    )
    .appendingPathComponent("com.enterpriseagent.bridge/receipts")
    let journal = try ReceiptStore(dir)
    guard try journal.ready() else { throw Failure.unknown }
    var response: [String: Any] = [
      "host": host, "department": department, "instance": instance, "generation": generation,
    ]
    if c.kind == "probe" {
      guard owner.status == "unpaired" else { throw Failure.unavailable }
      response["status"] = "ready"
    } else {
      guard let g = c.grant, let effect = c.effect.flatMap(UUID.init(uuidString:)),
        let op = c.operation
      else { throw Failure.stale }
      let epoch = UInt64(g.epoch)
      response["request"] = g.request
      if c.kind == "reserve" {
        if pending != c || !owner.permits(epoch) {
          guard journal.state(effect) == .absent else { throw Failure.unknown }
          try owner.grant(epoch, ms: Int(g.expires - now))
          pending = c
        }
        response["status"] = "reserved"
      } else {
        guard pending?.grant == g, pending?.run == c.run, pending?.effect == c.effect,
          pending?.operation == c.operation
        else { throw Failure.stale }
        pending = nil
        do {
          try owner.accept(epoch, seq: 1)
          let driver = try FixtureDriver(owner: owner, epoch: epoch, team: team)
          var output = Data()
          try journal.perform(effect) {
            do {
              let node = try driver.field()
              let baseline = try driver.geometry(node)
              try driver.checkTarget(node, baseline)
              guard driver.attr(node, kAXValueAttribute) as? String == "fixture" else {
                return false
              }
              if op == "edit_copy" { try driver.reversibleCheck() }
              if op == "export" { output = try FixtureExport.render() }
              try driver.checkTarget(node, baseline)
              return try CFEqual(driver.field(), node)
                && driver.attr(node, kAXValueAttribute) as? String == "fixture"
            } catch { return false }
          }
          try owner.finish(epoch)
          response["status"] = "verified"
          response["digest"] = SHA256.hash(data: output.isEmpty ? bytes : output).map {
            String(format: "%02x", $0)
          }.joined()
          if !output.isEmpty { response["pdf"] = output.base64EncodedString() }
        } catch {
          owner.stop()
          throw error
        }
      }
    }
    return try JSONSerialization.data(withJSONObject: response)
  }
}
