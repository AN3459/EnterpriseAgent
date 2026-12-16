import CryptoKit
import Foundation

@objc public protocol BridgeControl {
  func challenge(_ random: Data, reply: @escaping (Data) -> Void)
  func health(_ tag: Data, sequence: UInt64, reply: @escaping (Data) -> Void)
  func pilotCommand(_ bytes: Data, tag: Data, reply: @escaping (Data) -> Void)
  func pause(_ reply: @escaping (Bool) -> Void)
}
/// No arbitrary command or frame stream. Only installed IT-signed controller clients.
public final class TrustedConnection: NSObject, NSXPCListenerDelegate, BridgeControl {
  private let exchange = Challenge()
  let team: String
  let owner: ConsoleOwner
  let pilot: Pilot?
  public init(team: String, owner: ConsoleOwner, pilot: Pilot? = nil) {
    self.pilot = pilot
    self.team = team
    self.owner = owner
  }
  public static func requirement(_ team: String, id: String) throws -> String {
    guard team.utf8.count == 10, team.range(of: "^[A-Z0-9]+$", options: .regularExpression) != nil,
      ["com.enterpriseagent.controller", "com.enterpriseagent.bridge"].contains(id)
    else { throw Failure.unavailable }
    return
      "anchor apple generic and certificate leaf[subject.OU] = \"\(team)\" and identifier \"\(id)\""
  }
  public func listener(_ listener: NSXPCListener, shouldAcceptNewConnection c: NSXPCConnection)
    -> Bool
  {
    guard c.effectiveUserIdentifier == getuid(),
      let requirement = try? Self.requirement(team, id: "com.enterpriseagent.controller")
    else { return false }
    c.setCodeSigningRequirement(requirement)
    c.exportedInterface = NSXPCInterface(with: BridgeControl.self)
    let channel = TrustedConnection(team: team, owner: owner, pilot: pilot)
    c.exportedObject = channel
    c.interruptionHandler = { [owner] in owner.stop() }
    // Each signed controller is short-lived. No transport carries more than
    // one request. Unexpected termination while acting must fence the console.
    c.invalidationHandler = {
      channel.disconnected()
    }
    c.resume()
    return true
  }
  public static func client(_ team: String) throws -> NSXPCConnection {
    let c = NSXPCConnection(machServiceName: "com.enterpriseagent.bridge.control")
    c.setCodeSigningRequirement(try requirement(team, id: "com.enterpriseagent.bridge"))
    c.remoteObjectInterface = NSXPCInterface(with: BridgeControl.self)
    c.resume()
    return c
  }
  public func challenge(_ random: Data, reply: @escaping (Data) -> Void) {
    do {
      try exchange.pair(with: random)
      reply(exchange.offer + (try exchange.sign(random + exchange.offer)))
    } catch { reply(Data()) }
  }
  public func health(_ tag: Data, sequence: UInt64, reply: @escaping (Data) -> Void) {
    do {
      try exchange.verify(tag, seq: sequence, command: "health")
      DispatchQueue.main.async { [owner] in
        var health = Health.probe()
        health.localOwner = owner.status
        reply((try? JSONEncoder().encode(health)) ?? Data())
      }
    } catch { reply(Data()) }
  }
  private let lock = NSLock()
  private var inFlight = false
  private func disconnected() {
    if lock.withLock({ inFlight }) { owner.stop() }
  }
  public func pilotCommand(_ bytes: Data, tag: Data, reply: @escaping (Data) -> Void) {
    guard bytes.count <= 4096, let pilot else {
      reply(Data())
      return
    }
    do {
      try exchange.verify(tag, seq: 1, command: "pilot/" + bytes.base64EncodedString())
      lock.withLock { inFlight = true }
      Task { @MainActor in
        defer { self.lock.withLock { self.inFlight = false } }
        guard let result = try? pilot.handle(bytes),
          let proof = try? self.exchange.sign(bytes + result)
        else {
          reply(Data())
          return
        }
        reply(proof + result)
      }
    } catch { reply(Data()) }
  }
  public func pause(_ reply: @escaping (Bool) -> Void) {
    owner.stop()
    reply(true)
  }
}
