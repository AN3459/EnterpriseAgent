import CryptoKit
import Foundation

/// Each signed XPC connection gets a fresh exchange. No reusable bearer or machine key
/// travels over the connection. Pausing is always possible without a live grant.
public final class Challenge {
  private let secret = Curve25519.KeyAgreement.PrivateKey()
  private let identity = UUID()
  private let lock = NSLock()
  private var key: SymmetricKey?
  private var deadline = ContinuousClock.now
  private var sequence: UInt64 = 0
  public init() {}
  public var offer: Data { secret.publicKey.rawRepresentation + Data(identity.uuidString.utf8) }
  public func pair(with peer: Data) throws {
    try lock.withLock {
      guard peer.count == 68, peer != offer, key == nil else { throw Failure.stale }
      let publicKey = try Curve25519.KeyAgreement.PublicKey(rawRepresentation: peer.prefix(32))
      let shared = try secret.sharedSecretFromKeyAgreement(with: publicKey)
      let salt = offer.lexicographicallyPrecedes(peer) ? offer + peer : peer + offer
      key = shared.hkdfDerivedSymmetricKey(
        using: SHA256.self, salt: salt, sharedInfo: Data("desktop_v1".utf8), outputByteCount: 32)
      deadline = .now + .seconds(8)
    }
  }
  public func sign(_ payload: Data) throws -> Data {
    try lock.withLock {
      guard let key, deadline > .now else { throw Failure.stale }
      return Data(HMAC<SHA256>.authenticationCode(for: payload, using: key))
    }
  }
  public func verify(_ tag: Data, seq: UInt64, command: String) throws {
    try lock.withLock {
      guard let key, deadline > .now, seq == sequence + 1, seq <= 6,
        HMAC<SHA256>.isValidAuthenticationCode(
          tag, authenticating: Data("desktop_v1/\(seq)/\(command)".utf8), using: key)
      else { throw Failure.stale }
      sequence = seq
    }
  }
}
