import CryptoKit
import Foundation

public enum Failure: Error { case unavailable, stale, unknown }
public final class ConsoleOwner {
  private let lock = NSLock()
  private enum Phase { case paused, ready, active, quarantined }
  private var phase = Phase.paused
  private var started = ContinuousClock.now
  public var status: String {
    lock.withLock {
      switch phase {
      case .paused: return "human_owned"
      case .ready: return "unpaired"
      case .quarantined: return "quarantined"
      case .active: return until > .now ? "busy" : "quarantined"
      }
    }
  }
  private var epoch: UInt64 = 0
  private var until: ContinuousClock.Instant = .now
  private var count = 0
  public init() {}
  public func stop() {
    lock.withLock {
      if phase != .quarantined { phase = .paused }
      until = .now
    }
  }
  public func giveBack(clean: Bool) {
    lock.withLock {
      guard phase != .active else { return }
      phase = clean ? .ready : .quarantined
      until = .now
    }
  }
  public func grant(_ next: UInt64, ms: Int) throws {
    try lock.withLock {
      guard phase == .ready, next > epoch, until <= .now, (1...8000).contains(ms) else {
        throw Failure.stale
      }
      epoch = next
      count = 0
      phase = .active
      started = .now
      until = started + .milliseconds(ms)
    }
  }
  public func finish(_ current: UInt64) throws {
    try lock.withLock {
      guard phase == .active, epoch == current, until > .now else { throw Failure.stale }
      phase = .ready
      until = .now
    }
  }
  public func heartbeat(_ current: UInt64, ms: Int) throws {
    try lock.withLock {
      let now = ContinuousClock.now
      guard phase == .active, current == epoch, until > now, (1...8000).contains(ms) else {
        throw Failure.stale
      }
      until = min(started + .seconds(20), now + .milliseconds(ms))
    }
  }
  public func accept(_ current: UInt64, seq: Int) throws {
    try lock.withLock {
      guard phase == .active, current == epoch, seq == count + 1, seq <= 6, until > .now else {
        throw Failure.stale
      }
      count = seq
    }
  }
  public func permits(_ current: UInt64) -> Bool {
    lock.withLock { phase == .active && current == epoch && until > .now }
  }
}

public final class ReceiptStore {
  private let root: URL
  public init(_ dir: URL) throws {
    root = dir
    try FileManager.default.createDirectory(
      at: dir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
  }
  // The bridge holds the machine lock. Serialize the journal check and the
  // action even if two requests arrive concurrently on distinct connections.
  private static let gate = NSLock()
  public enum State: Equatable { case absent, observed, unknown }
  public func state(_ effect: UUID) -> State {
    let file = root.appendingPathComponent(effect.uuidString)
    let fd = open(file.path, O_RDONLY | O_NONBLOCK | O_NOFOLLOW)
    guard fd >= 0 else { return errno == ENOENT ? .absent : .unknown }
    defer { close(fd) }
    var info = stat()
    let done = Array("dispatching\nobserved\n".utf8)
    guard fstat(fd, &info) == 0, info.st_mode & S_IFMT == S_IFREG,
      info.st_nlink == 1, info.st_uid == getuid(), info.st_size == done.count
    else { return .unknown }
    var bytes = [UInt8](repeating: 0, count: done.count)
    guard read(fd, &bytes, done.count) == done.count, bytes == done else { return .unknown }
    return .observed
  }
  public func ready() throws -> Bool {
    let names = try FileManager.default.contentsOfDirectory(atPath: root.path)
    return names.allSatisfy { name in
      guard let id = UUID(uuidString: name), name == id.uuidString else { return false }
      return state(id) == .observed
    }
  }
  private func begin(_ effect: UUID) throws -> Int32 {
    guard Self.gate.try() else { throw Failure.unavailable }
    defer { Self.gate.unlock() }
    guard try ready() else { throw Failure.unknown }
    let file = root.appendingPathComponent(effect.uuidString)
    let fd = open(file.path, O_CREAT | O_EXCL | O_WRONLY | O_NOFOLLOW, 0o600)
    guard fd >= 0 else { throw Failure.unknown }
    var committed = false
    defer { if !committed { close(fd) } }
    let directory = open(root.path, O_RDONLY | O_DIRECTORY)
    guard directory >= 0 else { throw Failure.unknown }
    defer { close(directory) }
    guard write(fd, "dispatching\n", 12) == 12, fsync(fd) == 0, fsync(directory) == 0 else {
      throw Failure.unknown
    }
    committed = true
    return fd
  }
  private func finish(_ fd: Int32) throws {
    guard write(fd, "observed\n", 9) == 9, fsync(fd) == 0
    else { throw Failure.unknown }
  }

  public func perform(_ effect: UUID, work: () -> Bool) throws {
    let fd = try begin(effect)
    defer { close(fd) }
    guard work() else { throw Failure.unknown }
    try finish(fd)
  }
  @MainActor public func performProbe(_ effect: UUID, work: () async throws -> Void) async throws {
    let fd = try begin(effect)
    defer { close(fd) }
    do { try await work() } catch { throw Failure.unknown }
    try finish(fd)
  }
}
