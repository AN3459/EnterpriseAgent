import CryptoKit
import Foundation

@objc public protocol BridgeControl {
  func challenge(_ random: Data, reply: @escaping (Data) -> Void)
  func pause(_ reply: @escaping (Bool) -> Void)
}
/// No arbitrary command or frame stream. Only installed IT-signed controller clients.
public final class TrustedConnection: NSObject, NSXPCListenerDelegate, BridgeControl {
  let team: String
  let owner: ConsoleOwner
  public init(team: String, owner: ConsoleOwner) {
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
    c.exportedObject = self
    c.interruptionHandler = { [owner] in owner.stop() }
    c.invalidationHandler = { [owner] in owner.stop() }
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
    guard random.count == 32 else {
      reply(Data())
      return
    }
    reply(Data(SHA256.hash(data: random + Data("desktop_v1".utf8))))
  }
  public func pause(_ reply: @escaping (Bool) -> Void) {
    owner.stop()
    reply(true)
  }
}
