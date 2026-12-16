import CryptoKit
import Foundation

public enum Failure: Error { case unavailable, stale, unknown }
public final class ConsoleOwner {
  private let lock = NSLock()
  private var held = true
  private var epoch: UInt64 = 0
  private var until: ContinuousClock.Instant = .now
  private var count = 0
  public init() {}
  public func stop() {
    lock.withLock {
      held = true
      until = .now
    }
  }
  public func giveBack(clean: Bool) {
    lock.withLock {
      held = !clean
      until = .now
    }
  }
  public func grant(_ next: UInt64, ms: Int) throws {
    try lock.withLock {
      guard !held, next > epoch, until <= .now, (1...8000).contains(ms) else { throw Failure.stale }
      epoch = next
      count = 0
      until = .now + .milliseconds(ms)
    }
  }
  public func accept(_ current: UInt64, seq: Int) throws {
    try lock.withLock {
      guard !held, current == epoch, seq == count + 1, seq <= 6, until > .now else {
        throw Failure.stale
      }
      count = seq
    }
  }
  public func permits(_ current: UInt64) -> Bool {
    lock.withLock { !held && current == epoch && until > .now }
  }
}

public final class ReceiptStore {
  private let root: URL
  public init(_ dir: URL) throws {
    root = dir
    try FileManager.default.createDirectory(
      at: dir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
  }
  public func perform(_ effect: UUID, work: () -> Bool) throws {
    let file = root.appendingPathComponent(effect.uuidString)
    let fd = open(file.path, O_CREAT | O_EXCL | O_WRONLY | O_NOFOLLOW, 0o600)
    guard fd >= 0 else { throw Failure.unknown }
    defer { close(fd) }
    let directory = open(root.path, O_RDONLY | O_DIRECTORY)
    guard directory >= 0 else { throw Failure.unknown }
    defer { close(directory) }
    guard write(fd, "dispatching\n", 12) == 12, fsync(fd) == 0, fsync(directory) == 0, work(),
      write(fd, "observed\n", 9) == 9, fsync(fd) == 0
    else { throw Failure.unknown }
  }
}
